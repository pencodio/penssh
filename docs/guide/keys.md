# Keys

This page explains how PenSSH uses SSH keys: how you give a profile its key, when PenSSH asks for
a passphrase, how long a key stays unlocked, and what the server sees. The examples use the
server `web-01.example.com` and the user `deploy`.

In short: each profile has its own key. You choose the key file once. The first time a terminal,
an SFTP window or another program needs the key, PenSSH asks for its passphrase. Then the key
stays unlocked for a while, and every terminal and SFTP window that uses it logs in without
asking. The key stays in its file: PenSSH keeps only its path and never copies the key.

## Give a profile a key

Open **New profile** or **Edit profile**. **Login with** has two choices, **Key** and
**Password**. With **Key**, the **Key** field shows the key file of the profile.

![The Key field of a profile that has a key](images/keys-1.2.png)

A new profile has no key yet. Click **Import key…**.

![The Key field with no key yet](images/keys-1.2e.png)

1. Click **Import key…**. The Windows file picker opens in your `~/.ssh` folder with the title
   "Choose the key file".
2. Choose the **private** key file this server accepts, for example `id_ed25519`, not
   `id_ed25519.pub`.
3. Click **Save**.

To use another key later, click **Change…** and choose another file.

What you should know:

- PenSSH keeps only the **path** of the key file in `%APPDATA%\penssh\profiles.toml`. It never
  copies the key and never changes the file. A path under your user folder is written as `~/…`.
- PenSSH reads OpenSSH keys and PuTTY `.ppk` keys (PPK version 2 and 3), with or without a
  passphrase.
- PenSSH checks the file when you pick it. The key box then shows the file name, the key type
  (for example "ED25519" or "RSA 4096 · PPK v3"), the path, and a chip: **Unlocked** or
  **Locked**. If the file is not usable, PenSSH keeps the old key and shows a red line under the
  box:
  - "<name> is a public key. Choose the private key file next to it (the one without .pub)."
  - "<name> is not a private key file PenSSH can read."
  - "<name> could not be read: <reason>."
- Under the box PenSSH can show warnings: "No passphrase: anyone who copies this file can log in"
  and "Other Windows accounts can read this file".
- If you switch **Login with** to **Password** and back, the chosen key stays until you click
  **Save**. A profile saved with **Password** keeps no key.
- **Save** with no key gives "Import the key file this server accepts." and marks the box. If the
  file was deleted, it says "No file at <path>." Click **Change…** to choose another one.
- In the hosts list, the **Login** column shows the key's file name. A key profile with no file
  shows a yellow **No key** chip. Click **Terminal** or **SFTP** on such a profile and **Edit
  profile** opens with the box marked, instead of connecting.

Several profiles can use the same key file. They share one unlocked key.

## The passphrase is asked once

A key file can be protected by a **passphrase**: a password that decrypts the key. PenSSH asks for
it the first time something needs the key.

- **Terminal.** Before the terminal opens, PenSSH comes to the front with the dialog "Unlock
  <file name>". Type the passphrase and click **Unlock and open terminal**. **Cancel**
  (or Escape) opens no terminal. A wrong passphrase shows "Wrong passphrase. Try again."
- **SFTP window.** The window asks in its own prompt, as it does for a password.
- **Other programs.** A script or an AI agent that logs in with `penssh ssh` gets a prompt in
  PenSSH that asks whether to allow it. If the key is locked, the same prompt asks for the
  passphrase. See [Other programs and AI agents](other-programs.md).

![The dialog that asks for a passphrase before a terminal](images/keys-1.6.png)

After the key is unlocked, terminals, SFTP windows and allowed programs of every profile with that
key log in without asking, until the key locks. A key without a passphrase is unlocked without a
dialog.

### Remember in Windows Credential Manager

In the dialog, tick **Remember in Windows Credential Manager** to save the passphrase. It is saved
only after it worked. The next time PenSSH needs the key, it unlocks the key without asking.

- The passphrase is saved in **Windows Credential Manager** only, under the name
  `penssh/key/<fingerprint>` (the fingerprint is the key's SHA256 fingerprint). Windows protects
  it with your Windows account. PenSSH never writes a passphrase to a file, a log, a command line
  or an environment variable. The passphrase field is wiped when the dialog closes.
- Profiles with the same key share the saved passphrase.
- To delete it, open **Edit profile**. Under the key box, a line with a green lock says
  "Passphrase saved in Windows Credential Manager". Click **Forget**. PenSSH deletes the entry
  at once. You can also delete the entry `penssh/key/<fingerprint>` in Credential Manager
  yourself.

Passwords of profiles with **Login with Password** are saved the same way, under the name
`penssh/<profile id>`.

## How long a key stays unlocked

An unlocked key lives in the memory of PenSSH. It is not saved on disk.

Click **Settings** next to the search box (or choose **File** > **Settings…**) to open the
**Settings** dialog.

![The Settings dialog](images/keys-1.7.png)

**Lock unlocked keys after** has four choices:

- **15 minutes**
- **1 hour** (the default)
- **4 hours**
- **Until PenSSH closes**

Each key locks that long after it was unlocked. When a key locks, PenSSH wipes it from memory and
asks for the passphrase again the next time it is needed. A new time applies to the keys that are
already unlocked as well. If you start a terminal with a key that would lock within 60 seconds,
the timer of that key starts again for a full period, so `ssh.exe` can still log in.

Closing PenSSH always wipes every key, whatever you chose.

**Default terminal** in the same dialog is used by every terminal PenSSH opens: for profiles,
`~/.ssh/config` hosts and the SFTP window. The section **Other programs** is described in
[Other programs and AI agents](other-programs.md). Click **Save** to apply the values. They are written to
`%APPDATA%\penssh\settings.toml`:

```toml
[keys]
lock_after = "1h"              # "15m", "1h", "4h" or "never"

[terminal]
default = "windows-terminal"   # or "pwsh", "powershell"
```

(`never` is the stored name of **Until PenSSH closes**.) PenSSH keeps the other values of the file
when it saves, but not comments.

### The status bar

While at least one key is unlocked, a status bar at the bottom of the main window shows a green
dot, "1 key unlocked" or "N keys unlocked", and "· the first locks in M min". Click **Lock all**
to wipe every key at once. **Lock all** also ends the permissions that you gave to other programs.
With **Until PenSSH closes**, the "first locks" part is left out. The bar is hidden while no key
is unlocked, unless a program is allowed or a request of a program waits. It then says "No key
unlocked", and, for programs, "· 1 program allowed" with an **Activity** button (see
[Other programs and AI agents](other-programs.md)).

![The main window with the status bar](images/keys-1.1.png)

If the built-in agent cannot start, the bar shows "Agent not running." with the reason and
"terminals ask for passphrases". Then `ssh.exe` asks for the passphrase in the terminal itself.

## Terminals and the built-in agent

PenSSH has a built-in **agent**: a small program inside PenSSH that holds unlocked keys and signs
for `ssh.exe`, so `ssh.exe` never needs the key itself. The agent listens on a **named pipe**, a
Windows channel between programs on one PC. Its name is `\\.\pipe\penssh-agent-<your Windows
user name>`, with 16 random digits added for the terminals that PenSSH opens. PenSSH makes the
name new at each start and never writes it to a file. Only your Windows account can open the pipe,
and other computers cannot. Other programs reach the agent through a second pipe, without the
digits; PenSSH asks you before such a program uses a key. See
[Other programs and AI agents](other-programs.md).

For a profile with a key, **Terminal** starts `ssh.exe` with the pipe and the **public** key:

```
ssh -o IdentityAgent=<the pipe> -i <public key file> -o IdentitiesOnly=yes deploy@web-01.example.com
```

(The port, a ProxyJump and the other options are added as the profile says. `ssh` reads a
backslash in an option value as an escape, so PenSSH writes each backslash of the pipe name
twice.) `ssh.exe` signs with the key in the agent, and only with that key.

A **ProxyJump** is a jump host: `ssh` connects to it first and reaches the server through it.

PenSSH writes the public key to `%LOCALAPPDATA%\penssh\public\<name>.pub`. The name is made from
the key's fingerprint. These files hold public keys only; they are not secret. PenSSH never
cleans the folder, and you can delete it safely. This is also why `.ppk` keys and encrypted keys
without a `.pub` file work in terminals: `ssh.exe` cannot read their public part itself.

If the agent does not run, `ssh.exe` gets `-i <private key file> -o IdentitiesOnly=yes` and asks
for the passphrase in the terminal.

If the key file is gone or cannot be read, an error banner says "Could not open a terminal for
<profile>." with the path, the reason and "Choose another key in Edit profile."

## Hosts of `~/.ssh/config`

The hosts of `~/.ssh/config` have no key field. A terminal runs `ssh <name>`, and `ssh.exe` reads
the `IdentityFile` lines of the config itself. PenSSH does not unlock those keys first, so `ssh.exe`
may ask for a passphrase in the terminal. The exception is a host with the same name as a PenSSH
profile, when `~/.ssh/config` includes PenSSH's hosts: `ssh.exe` then uses the profile's key too, so
PenSSH unlocks that key first and may ask for its passphrase. SFTP windows of these hosts use their `IdentityFile`
keys and ask in PenSSH when a key is locked. Click **Import** on a host to make a profile from it.

On the card "From ~/.ssh/config", **Open ~/.ssh/config** (also **File** > **Open SSH config…**)
opens the file in your editor. The file has no extension, so Windows may ask which app to use. When
you save the file, the hosts list changes by itself. If the file does not exist, the button is off:
"There is no ~/.ssh/config file." If it cannot be opened, a banner says "Could not open
~/.ssh/config."

PenSSH changes `~/.ssh/config` in one case only: when you click **Add to ~/.ssh/config…** in
**Settings** and confirm, it adds two lines at the top of the file. See
[Other programs and AI agents](other-programs.md).

## Security notes

- The **server** only sees your public key and a signature that proves you hold the private key.
  The private key never leaves your PC, and neither does the passphrase.
- Passphrases and passwords are kept in **Windows Credential Manager** only. Unlocked keys are in
  PenSSH's memory only, and PenSSH wipes them when they lock and when it closes. The agent's pipes
  are open to your Windows account only. PenSSH does not forward the agent to servers. A program
  that is not PenSSH must be allowed by you before it uses a key (see
  [Other programs and AI agents](other-programs.md), which also lists the limits of that prompt).
- `profiles.toml`, the public key files and the backup described below hold no secrets.
- **One key per profile** also avoids the error "Too many authentication failures". A server
  counts every key that `ssh` offers, and refuses you after a few wrong tries. The terminal of a
  profile offers only the key of that profile (`IdentitiesOnly=yes`), so it tries one key, not
  all the keys of your agent.
- **Add a passphrase to a key that has none.** In PowerShell, run
  `ssh-keygen -p -f <key file>` (for example `ssh-keygen -p -f ~/.ssh/id_ed25519`) and type the
  new passphrase twice. This changes the key file, so copy it first if you are not sure. Best do
  it before you import the key. If PenSSH already unlocked the key, click **Lock all** so PenSSH
  asks for the new passphrase.
- Keys without a passphrase, and key files that other Windows accounts can read, get a warning
  under the key box.

## Profiles from an older PenSSH

Older versions had a third choice, **Agent**, and a **Keys** page. Both are gone. When PenSSH
reads a `profiles.toml` with `login = "agent"`, it changes those profiles to **Key** and picks a
key file for each one. The first match wins:

1. the profile's own `key_file`, if it has one;
2. the first `IdentityFile` of the `~/.ssh/config` host with the same name or the same
   `HostName` as the profile's host (only when exactly one host matches);
3. the only key of the old `keys.toml`, if it lists exactly one;
4. the only one of `~/.ssh/id_ed25519`, `~/.ssh/id_ecdsa` and `~/.ssh/id_rsa` that exists, if
   exactly one does;
5. otherwise no file: the profile shows **No key**.

Before it rewrites the file, PenSSH copies the old one to `%APPDATA%\penssh\profiles.toml.before-keys`.
It does this once and never overwrites that copy. The old `keys.toml` is not changed or deleted;
PenSSH takes only its lock time from it, once, when `settings.toml` has none. PenSSH shows no
message about the migration. If `profiles.toml` cannot be read, PenSSH changes nothing.

## What PenSSH does not do

There is no key store (PenSSH does not copy keys into itself), no key generator, no "copy my
public key to the server" helper and no key rotation.
Create keys with `ssh-keygen` and add the public key to `~/.ssh/authorized_keys` on the server
yourself.
