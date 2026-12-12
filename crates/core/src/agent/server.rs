//! The SSH agent protocol, as far as PenSSH serves it: list keys and sign. Everything else
//! (adding, removing or locking keys, extensions) gets `SSH_AGENT_FAILURE`, so programs on the
//! pipe cannot change the key list; only PenSSH itself can.
//!
//! See draft-miller-ssh-agent: every message is a 4-byte big-endian length and that many bytes,
//! the first of which is the message type.

use std::sync::{Arc, RwLock};

use russh::keys::signature::Signer;
use russh::keys::ssh_encoding::Encode;
use russh::keys::ssh_key::private::KeypairData;
use russh::keys::ssh_key::{HashAlg, PrivateKey, Signature};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The largest message PenSSH reads; a longer one closes the connection.
pub const MAX_FRAME: usize = 256 * 1024;

/// `SSH_AGENT_FAILURE`.
const FAILURE: u8 = 5;
/// `SSH_AGENTC_REQUEST_IDENTITIES`.
const REQUEST_IDENTITIES: u8 = 11;
/// `SSH_AGENT_IDENTITIES_ANSWER`.
const IDENTITIES_ANSWER: u8 = 12;
/// `SSH_AGENTC_SIGN_REQUEST`.
const SIGN_REQUEST: u8 = 13;
/// `SSH_AGENT_SIGN_RESPONSE`.
const SIGN_RESPONSE: u8 = 14;
/// Sign flag: RSA with SHA-256 (`rsa-sha2-256`).
const RSA_SHA2_256: u32 = 2;
/// Sign flag: RSA with SHA-512 (`rsa-sha2-512`).
const RSA_SHA2_512: u32 = 4;

/// One unlocked key the pipe can use.
#[derive(Clone)]
pub struct ServedKey {
    /// The public key in SSH wire format: what ssh sends to pick a key.
    pub blob: Vec<u8>,
    /// The comment shown by `ssh-add -l`: the key file name.
    pub comment: String,
    /// The decrypted key. It is wiped when the last copy is dropped.
    pub key: Arc<PrivateKey>,
}

impl ServedKey {
    /// Wraps a decrypted key for the pipe.
    ///
    /// @param key the decrypted key.
    /// @param comment the name `ssh-add -l` shows.
    /// @return the served key, or None when its public part cannot be encoded.
    pub fn new(key: Arc<PrivateKey>, comment: &str) -> Option<ServedKey> {
        let blob = key.public_key().key_data().encode_vec().ok()?;
        Some(ServedKey {
            blob,
            comment: comment.to_owned(),
            key,
        })
    }
}

/// The keys the pipe serves, shared with the engine that unlocks and locks them.
pub type KeyRing = Arc<RwLock<Vec<ServedKey>>>;

/// Serves one client until it closes the connection or sends a message that is too long.
///
/// @param stream the connected pipe.
/// @param ring the unlocked keys.
pub async fn serve_connection<S>(mut stream: S, ring: KeyRing)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    while let Some(request) = read_frame(&mut stream).await {
        let keys = unlocked_keys(&ring);
        let reply = respond_off_thread(request, keys).await;
        if !write_frame(&mut stream, &reply).await {
            return;
        }
    }
}

/// Serves one client of the pipe for other programs (docs/spec.md, Milestone 11, "Keys on the
/// pipe for other programs"): the key list is every profile's key, locked or not, and a
/// signature is made only after the gate allows it (and the key is unlocked by then).
/// Everything else gets `SSH_AGENT_FAILURE`.
///
/// @param stream the connected pipe.
/// @param client the client's process id (0 when unknown).
/// @param ring the unlocked keys.
/// @param slot where the gate is; without one nothing is listed or signed.
pub async fn serve_programs<S>(mut stream: S, client: u32, ring: KeyRing, slot: super::ProgramsSlot)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    while let Some(request) = read_frame(&mut stream).await {
        let gate = match slot.read() {
            Ok(gate) => gate.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        let reply = match (request.split_first(), gate) {
            (Some((&REQUEST_IDENTITIES, _)), Some(gate)) => {
                let listed = gate.identities().await;
                identities_answer(
                    listed
                        .iter()
                        .map(|(blob, comment)| (blob.as_slice(), comment.as_str())),
                )
            }
            (Some((&REQUEST_IDENTITIES, _)), None) => identities(&[]),
            (Some((&SIGN_REQUEST, body)), Some(gate)) => {
                let mut reader = body;
                let allowed = match take_string(&mut reader) {
                    Some(blob) => gate.allow_signature(client, blob).await,
                    None => false,
                };
                if allowed {
                    let keys = unlocked_keys(&ring);
                    respond_off_thread(request, keys).await
                } else {
                    vec![FAILURE]
                }
            }
            _ => vec![FAILURE],
        };
        if !write_frame(&mut stream, &reply).await {
            return;
        }
    }
}

/// A copy of the unlocked keys.
///
/// @param ring the shared ring.
/// @return the keys.
fn unlocked_keys(ring: &KeyRing) -> Vec<ServedKey> {
    match ring.read() {
        Ok(keys) => keys.clone(),
        Err(_) => Vec::new(),
    }
}

/// Reads one agent message.
///
/// @param stream the connection.
/// @return the message without its length, or None when the client closed the connection or
///   sent a message that is empty or too long.
async fn read_frame<S: AsyncRead + Unpin>(stream: &mut S) -> Option<Vec<u8>> {
    let mut length = [0_u8; 4];
    stream.read_exact(&mut length).await.ok()?;
    let size = usize::try_from(u32::from_be_bytes(length)).unwrap_or(usize::MAX);
    if size == 0 || size > MAX_FRAME {
        return None;
    }
    let mut request = vec![0_u8; size];
    stream.read_exact(&mut request).await.ok()?;
    Some(request)
}

/// Writes one agent message.
///
/// @param stream the connection.
/// @param reply the message without its length.
/// @return false when the connection failed.
async fn write_frame<S: AsyncWrite + Unpin>(stream: &mut S, reply: &[u8]) -> bool {
    let Ok(reply_length) = u32::try_from(reply.len()) else {
        return false;
    };
    let mut frame = Vec::with_capacity(reply.len() + 4);
    frame.extend_from_slice(&reply_length.to_be_bytes());
    frame.extend_from_slice(reply);
    stream.write_all(&frame).await.is_ok() && stream.flush().await.is_ok()
}

/// Answers one agent message; a signature is made on a blocking thread, as an RSA-4096 key takes
/// tens of milliseconds and the engine thread also runs the transfers.
///
/// @param request the message without its length: type byte and body.
/// @param keys the unlocked keys.
/// @return the answer without its length.
async fn respond_off_thread(request: Vec<u8>, keys: Vec<ServedKey>) -> Vec<u8> {
    respond_off_thread_with(request, keys, respond).await
}

/// [`respond_off_thread`] with another answerer (tests see which thread it runs on).
///
/// @param request the message without its length: type byte and body.
/// @param keys the unlocked keys.
/// @param answer makes the answer.
/// @return the answer without its length; a failure when a signature panicked.
async fn respond_off_thread_with(
    request: Vec<u8>,
    keys: Vec<ServedKey>,
    answer: fn(&[u8], &[ServedKey]) -> Vec<u8>,
) -> Vec<u8> {
    if request.first() != Some(&SIGN_REQUEST) {
        return answer(&request, &keys);
    }
    tokio::task::spawn_blocking(move || answer(&request, &keys))
        .await
        .unwrap_or_else(|_| vec![FAILURE])
}

/// Answers one agent message.
///
/// @param request the message without its length: type byte and body.
/// @param keys the unlocked keys.
/// @return the answer without its length.
pub fn respond(request: &[u8], keys: &[ServedKey]) -> Vec<u8> {
    match request.split_first() {
        Some((&REQUEST_IDENTITIES, _)) => identities(keys),
        Some((&SIGN_REQUEST, body)) => sign(body, keys).unwrap_or_else(|| vec![FAILURE]),
        _ => vec![FAILURE],
    }
}

/// Builds `SSH_AGENT_IDENTITIES_ANSWER`.
///
/// @param keys the unlocked keys.
/// @return the answer.
fn identities(keys: &[ServedKey]) -> Vec<u8> {
    identities_answer(
        keys.iter()
            .map(|key| (key.blob.as_slice(), key.comment.as_str())),
    )
}

/// Builds `SSH_AGENT_IDENTITIES_ANSWER` from public key blobs and their comments.
///
/// @param keys the blobs and comments, in order.
/// @return the answer.
fn identities_answer<'a>(keys: impl Iterator<Item = (&'a [u8], &'a str)>) -> Vec<u8> {
    let keys: Vec<(&[u8], &str)> = keys.collect();
    let mut answer = vec![IDENTITIES_ANSWER];
    let count = u32::try_from(keys.len()).unwrap_or(0);
    answer.extend_from_slice(&count.to_be_bytes());
    for (blob, comment) in keys.iter().take(usize::try_from(count).unwrap_or(0)) {
        put_string(&mut answer, blob);
        put_string(&mut answer, comment.as_bytes());
    }
    answer
}

/// Builds `SSH_AGENT_SIGN_RESPONSE` for a sign request.
///
/// @param body the request after its type byte: key blob, data, flags.
/// @param keys the unlocked keys.
/// @return the answer, or None to answer `SSH_AGENT_FAILURE`.
fn sign(body: &[u8], keys: &[ServedKey]) -> Option<Vec<u8>> {
    let mut reader = body;
    let blob = take_string(&mut reader)?;
    let data = take_string(&mut reader)?;
    let flags = take_u32(&mut reader).unwrap_or(0);
    let key = keys.iter().find(|key| key.blob == blob)?;
    let signature: Signature = match key.key.key_data() {
        KeypairData::Rsa(rsa) => {
            let hash = if flags & RSA_SHA2_512 != 0 {
                Some(HashAlg::Sha512)
            } else if flags & RSA_SHA2_256 != 0 {
                Some(HashAlg::Sha256)
            } else {
                None
            };
            (rsa, hash).try_sign(data).ok()?
        }
        other => other.try_sign(data).ok()?,
    };
    let encoded = signature.encode_vec().ok()?;
    let mut answer = vec![SIGN_RESPONSE];
    put_string(&mut answer, &encoded);
    Some(answer)
}

/// Appends an SSH string: a 4-byte length and the bytes.
///
/// @param out the message.
/// @param bytes the bytes.
fn put_string(out: &mut Vec<u8>, bytes: &[u8]) {
    let length = u32::try_from(bytes.len()).unwrap_or(0);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(bytes);
}

/// Reads a 4-byte big-endian number.
///
/// @param reader the rest of the message; moved past the number.
/// @return the number, or None when the message is too short.
fn take_u32(reader: &mut &[u8]) -> Option<u32> {
    let (head, rest) = reader.split_first_chunk::<4>()?;
    *reader = rest;
    Some(u32::from_be_bytes(*head))
}

/// Reads an SSH string.
///
/// @param reader the rest of the message; moved past the string.
/// @return the bytes, or None when the message is too short.
fn take_string<'a>(reader: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = usize::try_from(take_u32(reader)?).ok()?;
    if reader.len() < length {
        return None;
    }
    let (bytes, rest) = reader.split_at(length);
    *reader = rest;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::{
        FAILURE, IDENTITIES_ANSWER, MAX_FRAME, REQUEST_IDENTITIES, SIGN_RESPONSE, ServedKey,
        put_string, respond, respond_off_thread_with, serve_connection, take_string, take_u32,
    };
    use crate::agent::keys::tests::{ED25519_PLAIN, RSA_PEM};
    use russh::keys::signature::Verifier;
    use russh::keys::ssh_key::{Algorithm, HashAlg, Signature};
    use std::sync::{Arc, RwLock};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn served(text: &str, comment: &str) -> ServedKey {
        let key = russh::keys::decode_secret_key(text, None).unwrap();
        ServedKey::new(Arc::new(key), comment).unwrap()
    }

    fn sign_request(key: &ServedKey, data: &[u8], flags: u32) -> Vec<u8> {
        let mut request = vec![13];
        put_string(&mut request, &key.blob);
        put_string(&mut request, data);
        request.extend_from_slice(&flags.to_be_bytes());
        request
    }

    fn signature_of(answer: &[u8]) -> Signature {
        assert_eq!(answer[0], SIGN_RESPONSE);
        let mut reader = &answer[1..];
        let encoded = take_string(&mut reader).unwrap();
        Signature::try_from(encoded).unwrap()
    }

    #[test]
    fn lists_the_unlocked_keys() {
        let keys = [served(ED25519_PLAIN, "a"), served(RSA_PEM, "b")];
        let answer = respond(&[11], &keys);
        assert_eq!(answer[0], IDENTITIES_ANSWER);
        let mut reader = &answer[1..];
        assert_eq!(take_u32(&mut reader), Some(2));
        assert_eq!(take_string(&mut reader).unwrap(), keys[0].blob.as_slice());
        assert_eq!(take_string(&mut reader).unwrap(), b"a");
        assert_eq!(take_string(&mut reader).unwrap(), keys[1].blob.as_slice());
        assert_eq!(take_string(&mut reader).unwrap(), b"b");
        assert!(reader.is_empty());
        assert_eq!(respond(&[11], &[]), [IDENTITIES_ANSWER, 0, 0, 0, 0]);
    }

    #[test]
    fn signs_with_each_rsa_flag() {
        let key = served(RSA_PEM, "rsa");
        let public = key.key.public_key().clone();
        for (flags, hash) in [
            (0, None),
            (2, Some(HashAlg::Sha256)),
            (4, Some(HashAlg::Sha512)),
        ] {
            let answer = respond(
                &sign_request(&key, b"session data", flags),
                std::slice::from_ref(&key),
            );
            let signature = signature_of(&answer);
            assert_eq!(signature.algorithm(), Algorithm::Rsa { hash });
            Verifier::verify(&public, b"session data", &signature).unwrap();
        }
    }

    #[test]
    fn signs_with_ed25519() {
        let key = served(ED25519_PLAIN, "ed");
        let answer = respond(&sign_request(&key, b"data", 0), std::slice::from_ref(&key));
        let signature = signature_of(&answer);
        assert_eq!(signature.algorithm(), Algorithm::Ed25519);
        Verifier::verify(key.key.public_key(), b"data", &signature).unwrap();
    }

    /// The thread the last test answer ran on.
    static ANSWERED_ON: std::sync::Mutex<Option<std::thread::ThreadId>> =
        std::sync::Mutex::new(None);

    /// An answerer that notes its thread and answers as the agent does.
    fn noting_thread(request: &[u8], keys: &[ServedKey]) -> Vec<u8> {
        *ANSWERED_ON.lock().unwrap() = Some(std::thread::current().id());
        respond(request, keys)
    }

    /// An answerer that panics, as a broken signature would.
    fn panicking(_request: &[u8], _keys: &[ServedKey]) -> Vec<u8> {
        panic!("a broken signature");
    }

    #[test]
    fn a_signature_is_made_off_the_engine_thread_and_a_list_on_it() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let engine_thread = std::thread::current().id();
        let key = served(ED25519_PLAIN, "ed");
        let request = sign_request(&key, b"data", 0);
        let answer = runtime.block_on(respond_off_thread_with(
            request,
            vec![key.clone()],
            noting_thread,
        ));
        assert_eq!(answer[0], SIGN_RESPONSE);
        let signed_on = ANSWERED_ON.lock().unwrap().take().unwrap();
        assert_ne!(signed_on, engine_thread, "signed on a blocking thread");

        let answer = runtime.block_on(respond_off_thread_with(
            vec![REQUEST_IDENTITIES],
            vec![key.clone()],
            noting_thread,
        ));
        assert_eq!(answer[0], IDENTITIES_ANSWER);
        assert_eq!(ANSWERED_ON.lock().unwrap().take(), Some(engine_thread));

        // A signature that panics fails the request; the agent goes on.
        let answer = runtime.block_on(respond_off_thread_with(
            sign_request(&key, b"data", 0),
            vec![key],
            panicking,
        ));
        assert_eq!(answer, vec![FAILURE]);
    }

    #[test]
    fn refuses_unknown_keys_and_changes() {
        let key = served(ED25519_PLAIN, "ed");
        let other = served(RSA_PEM, "rsa");
        // A key that is not unlocked.
        assert_eq!(
            respond(&sign_request(&other, b"x", 0), std::slice::from_ref(&key)),
            [FAILURE]
        );
        // Add identity (17), remove identity (18), remove all (19), lock (22), unlock (23),
        // add constrained (25), extension (27).
        for kind in [17_u8, 18, 19, 22, 23, 25, 27] {
            let mut request = vec![kind];
            put_string(&mut request, b"anything");
            assert_eq!(
                respond(&request, std::slice::from_ref(&key)),
                [FAILURE],
                "type {kind}"
            );
        }
        assert_eq!(respond(&[], std::slice::from_ref(&key)), [FAILURE]);
        // A truncated sign request.
        assert_eq!(respond(&[13, 0, 0, 0, 9, 1], &[key]), [FAILURE]);
    }

    #[test]
    fn a_frame_that_is_too_long_closes_the_connection() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (server, mut client) = tokio::io::duplex(64);
            let ring = Arc::new(RwLock::new(Vec::new()));
            let task = tokio::spawn(serve_connection(server, ring));
            // A normal request is answered.
            client.write_all(&[0, 0, 0, 1, 11]).await.unwrap();
            let mut answer = [0_u8; 9];
            client.read_exact(&mut answer).await.unwrap();
            assert_eq!(answer, [0, 0, 0, 5, IDENTITIES_ANSWER, 0, 0, 0, 0]);
            // A too long one closes it.
            let too_long = u32::try_from(MAX_FRAME + 1).unwrap().to_be_bytes();
            client.write_all(&too_long).await.unwrap();
            task.await.unwrap();
            let mut rest = Vec::new();
            client.read_to_end(&mut rest).await.unwrap();
            assert!(rest.is_empty());
        });
    }
}
