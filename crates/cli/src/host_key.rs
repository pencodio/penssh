//! `penssh host-key <reason> <host> <port> [<type> <key>]` (docs/spec.md, Milestone 11, "Host
//! keys of other programs"): ssh's `KnownHostsCommand`. ssh runs it for each host it meets. A
//! call without a key (`ORDER`, which only asks for the preferred key types) prints nothing and
//! does not ask PenSSH. With a key, PenSSH checks it against `~/.ssh/known_hosts` and, for an
//! unknown or changed key, asks the user; a trusted key's `known_hosts` line is printed so ssh
//! goes on. It always exits 0: ssh decides with `StrictHostKeyChecking` when nothing is printed.

use penssh_core::other_programs::control::{
    ACCESS_WAIT_TIME, ControlAnswer, ControlRequest, HostKeyResult,
};

use crate::commands::{Audience, Command};
use crate::context::Context;
use crate::exit::Outcome;

/// `penssh host-key`, run by ssh as its `KnownHostsCommand`.
pub const COMMAND: Command = Command {
    name: "host-key",
    usage: "penssh host-key <reason> <host> <port> [<type> <key>]",
    description: &[],
    audience: Audience::Ssh,
    run: run_host_key,
};

/// Asks PenSSH about a server key and prints the `known_hosts` line when the user trusted it.
///
/// @param context the command's context.
/// @param args the words after `host-key`.
/// @return always 0.
fn run_host_key(context: &mut Context, args: &[String]) -> Outcome {
    let [reason, host, port, key_type, key] = args else {
        return Ok(0);
    };
    let Ok(port) = port.parse::<u16>() else {
        return Ok(0);
    };
    if reason == "ORDER" || key_type.is_empty() || key.is_empty() {
        return Ok(0);
    }
    let request = ControlRequest::HostKey {
        reason: reason.clone(),
        host: host.clone(),
        port,
        key_type: key_type.clone(),
        key: key.clone(),
    };
    let answer = context
        .system
        .ask(&context.places.control_pipe, &request, ACCESS_WAIT_TIME);
    if let Ok(ControlAnswer::HostKey {
        result: HostKeyResult::Trusted,
        line: Some(line),
    }) = answer
        && !line.contains(['\r', '\n'])
    {
        let _ = writeln!(context.out, "{line}");
        let _ = context.out.flush();
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use crate::test_support::{Call, TestSetup};
    use penssh_core::other_programs::control::{ControlAnswer, ControlRequest, HostKeyResult};

    #[test]
    fn order_and_calls_without_a_key_print_nothing_and_ask_nothing() {
        let setup = TestSetup::new("host-key-order");
        setup.system.set_running(true);
        for args in [
            &["host-key", "ORDER", "web-01.example.com", "22"][..],
            &["host-key", "ORDER", "web-01.example.com", "22", "", ""][..],
            &["host-key", "HOSTNAME", "web-01.example.com", "22", "", ""][..],
            &["host-key", "HOSTNAME", "web-01.example.com"][..],
        ] {
            let result = setup.run(args);
            assert_eq!(result.code, 0, "{args:?}");
            assert_eq!(result.out, "", "{args:?}");
            assert_eq!(result.err, "", "{args:?}");
        }
        assert!(
            setup.system.calls().is_empty(),
            "{:?}",
            setup.system.calls()
        );
    }

    #[test]
    fn a_trusted_key_prints_its_line_and_anything_else_prints_nothing() {
        let setup = TestSetup::new("host-key-answers");
        setup.system.set_running(true);
        let args = [
            "host-key",
            "HOSTNAME",
            "web-01.example.com",
            "2222",
            "ssh-ed25519",
            "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl",
        ];
        let line = "[web-01.example.com]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
        setup.system.push_answer(ControlAnswer::HostKey {
            result: HostKeyResult::Trusted,
            line: Some(line.to_owned()),
        });
        let result = setup.run(&args);
        assert_eq!(
            (result.code, result.out.as_str(), result.err.as_str()),
            (0, format!("{line}\n").as_str(), "")
        );
        assert!(matches!(
            setup.system.calls().last(),
            Some(Call::Ask(ControlRequest::HostKey { port: 2222, .. }))
        ));
        // Known (ssh found it already), Cancel, and PenSSH not running: nothing printed, exit 0.
        for answer in [
            Some(ControlAnswer::HostKey {
                result: HostKeyResult::Known,
                line: None,
            }),
            Some(ControlAnswer::HostKey {
                result: HostKeyResult::NotTrusted,
                line: None,
            }),
            None,
        ] {
            match answer {
                Some(answer) => setup.system.push_answer(answer),
                None => setup.system.set_running(false),
            }
            let result = setup.run(&args);
            assert_eq!(
                (result.code, result.out.as_str(), result.err.as_str()),
                (0, "", "")
            );
        }
    }
}
