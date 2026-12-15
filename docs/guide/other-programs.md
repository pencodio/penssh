# Other programs and AI agents

This page explains how other programs on your PC (a script, `ssh` in PowerShell, an AI coding agent such as Claude Code) can log in to your PenSSH profiles, and how PenSSH asks you first. The examples use the server `web-01.example.com`, the user `deploy` and a profile named `web-01`.

In short:

- The command `penssh` lets a program use a profile. `penssh ssh web-01 uptime` runs `ssh` for the profile `web-01`.
- The first time a program uses a profile, PenSSH shows a prompt and asks you: **Deny**, **Allow once**, **Allow for 1 hour** or **Allow until PenSSH closes**.
- Keys and passwords stay in PenSSH. The program never gets them.

## Two ways in

**`penssh ssh`** works everywhere: cmd, PowerShell, Windows Terminal, Git Bash, and from AI tools. It works for key profiles and for password profiles. It needs the `penssh` command, see "Add the penssh command to PATH" below.

**Plain `ssh`, `scp` and `sftp`** know your profiles by name (`ssh web-01`) after you add PenSSH's hosts to `~/.ssh/config`. This works only for key profiles, and only with the `ssh` of Windows (the OpenSSH Client of Windows; see [Installing OpenSSH Client](openssh-client.md)) in cmd, PowerShell or Windows Terminal.

Git Bash and MSYS2 run an `ssh` of their own. It cannot talk to PenSSH's agent. The **agent** is the small part of PenSSH that holds your unlocked keys and signs for `ssh`; it listens on a **named pipe**, a Windows channel between programs on one PC, and only the `ssh` of Windows can use that pipe. So in Git Bash, and for AI agents, use `penssh ssh`, not plain `ssh`. Claude Code on Windows runs its commands in Git Bash.

## Set it up in Settings

Click the gear button next to the search box, or choose **File** > **Settings…**. The section **Other programs** has two rows.

![The Settings dialog with the section Other programs](images/keys-1.7.png)

### ssh <host> with the ssh of Windows

PenSSH writes the file `%LOCALAPPDATA%\penssh\ssh_config` with one `Host` block for each profile. It writes the file again whenever your profiles change. Do not edit it.

The state line says **Not set up** until `~/.ssh/config` has an `Include` line for that file. Click **Add to ~/.ssh/config…**. PenSSH shows the two lines it will add.

![The confirmation with the two lines](images/programs-1.7d.png)

Click **Add**. PenSSH puts the two lines at the top of `~/.ssh/config` and changes nothing else. If the file does not exist, PenSSH creates it. The lines are at the top so that a PenSSH profile wins over a host of the same name further down. To undo it, delete the two lines.

While it writes, PenSSH keeps a copy of your old text in `~/.ssh/config.penssh-old` and deletes the copy afterwards. If PenSSH was killed halfway, the copy stays; Settings then says "~/.ssh/config.penssh-old is left from an earlier try; check it, then delete it." and **Add to ~/.ssh/config…** refuses to run until you delete the copy.

The state line then says "~/.ssh/config includes PenSSH's hosts". If the file cannot be changed, a red line says "~/.ssh/config could not be changed: <reason>."

The host name for `ssh` is made from the profile name: lower case, and every character other than a letter, digit, `.`, `_` or `-` becomes `-`. "Shop staging" is `shop-staging`. The dialog of a profile shows it: next to the **Name** label it says "Other programs: ssh <alias>". `penssh list` shows the same names.

### The penssh command on PATH

The zip of PenSSH holds the command as `penssh-cli.exe` and a helper, `penssh-askpass.exe` (see "Password profiles"), next to `penssh.exe`. They are not on `PATH`. Click **Add to PATH…** and confirm "Add the penssh command to PATH?". The dialog shows the folder `%LOCALAPPDATA%\penssh\cli`. PenSSH then:

- copies `penssh-cli.exe` there as `penssh.exe`, and `penssh-askpass.exe` beside it;
- writes a one-line note, `penssh-app.txt`, with the path of PenSSH's own `penssh.exe`, so `penssh open` and `penssh ssh` can start PenSSH;
- adds that folder to your user `PATH` (`HKCU\Environment`) and changes nothing else.

The folder of the app never goes on `PATH`, so the app `penssh.exe` and the command `penssh.exe` never meet. Terminals and programs that you start after this find `penssh`.

PenSSH makes the copy again each time it starts, when it differs from the files next to the app. After you unpack a new zip and start it, the command is the new version. If you keep more than one PenSSH folder, the one you started last owns the command. If a copy is in use (a running `penssh ssh`, for example), PenSSH renames it to `penssh.exe.old` and puts the new one in place; the `.old` file goes at a later start.

**Remove from PATH** takes the folder out of `PATH` and deletes the copy. Do this before you delete PenSSH.

If you used PenSSH 0.1.0 and added its `cli` folder to `PATH`, PenSSH swaps that entry for the new folder at its first start. The old `cli` folder stays on disk; you can delete it. Terminals that were open before keep their old `PATH` until you open them again.

The row says "Not available in this build" in a debug build made from source: such a build never copies anything. It says "<file> is missing next to penssh.exe" when `penssh-cli.exe` or `penssh-askpass.exe` is not there. If `PATH` still has the folder of an older PenSSH, a warning says "PATH still has the folder of an older PenSSH" with a button **Remove old folder**.

Under the row, PenSSH can show an amber line:

- "<file> is missing next to penssh.exe, so the copy on PATH is old." A file is missing next to the app; the copy stays as it is.
- "The copy on PATH could not be updated: <reason>."
- "The penssh command could not be moved to PenSSH's data folder: <reason>." The move from PenSSH 0.1.0 failed. The old folder stays on `PATH`, with **Remove old folder**.

If a copy cannot find PenSSH (it was moved or deleted), `penssh open` and `penssh ssh` exit with 3 and say "penssh: PenSSH was not found at <path>. Ask the user to start PenSSH; it updates the penssh command." Start PenSSH yourself once; it updates the copy. You can also run `penssh-cli.exe` straight from the unpacked zip folder; it finds the `penssh.exe` next to it.

## The penssh command

Run `penssh --help` to see the commands. The help is written for programs too.

| Command | What it does |
| --- | --- |
| `penssh list [--json]` | Lists the profiles: the host name for `ssh`, the login (`key` or `password`), `user@host:port` and the key's name. PenSSH does not need to run. It never shows a password or the path of a private key. |
| `penssh status [--json]` | Tells whether PenSSH runs, which keys are unlocked and which programs are allowed. |
| `penssh status <host> [--json]` | Tells whether the program that runs the command can use the host now, or what you must do first. It never asks you. |
| `penssh request <host> [--json]` | Asks you in PenSSH to allow the program to use the host. Waits up to 60 seconds. It connects to nothing. |
| `penssh ssh [ssh options] <host> [command]` | Runs the `ssh` of Windows for the profile. |
| `penssh open` | Starts PenSSH, or brings it to the front. |
| `penssh --version` | Prints the version. |

`--json` prints one object that starts with `"format": 1`. Later versions only add fields.

In `penssh list --json`, each profile has the fields `host` (the name for `ssh`), `name`, `hostname`, `port`, `user`, `login`, `proxy_jump` and `key`. `key` is `null` or has `name`, `type` and `fingerprint`. It has no `stored` field: keys stay in their files, and PenSSH has no key store.

`penssh ssh` uses the syntax of `ssh`: options before the host, the remote command after it. It finds the profile by its host name, then by its name, ignoring case.

```
penssh ssh web-01 uptime
penssh ssh -L 8080:localhost:80 web-01
```

What `penssh ssh` does for you:

- It runs `ssh.exe` from the folder `System32\OpenSSH` by its full path, never another `ssh.exe` on `PATH`. If it is not there, it says to install the OpenSSH Client of Windows.
- It starts PenSSH when it does not run (minimized) and prints "penssh: starting PenSSH...". It waits up to 15 seconds.
- It uses the profile's key through the agent, or, for a password profile, asks PenSSH for the password (see below).
- It does not let `ssh` ask a host key question in the terminal: it sets `StrictHostKeyChecking=yes`, so an unknown server is never accepted by typing "yes" (see "Host keys"). For a key profile it also sets `BatchMode=yes` and `PreferredAuthentications=publickey`, so a Deny, a timeout or a locked key ends the login at once instead of asking for a password or passphrase.
- It refuses `ssh` options that would change who is trusted or how `ssh` logs in: `-F`, `-i`, `-A`, `-J`, `-l`, `-p`, and `-o` with options such as `StrictHostKeyChecking`, `UserKnownHostsFile`, `IdentityFile`, `IdentityAgent`, `PreferredAuthentications`, `BatchMode`, `ProxyJump`, `ProxyCommand`, `User`, `Port` and `HostName`. It then says "penssh: <option> is set by PenSSH for this profile and cannot be given." and exits with 2. Other options work, for example `-L`, `-R`, `-D`, `-v`, `-t`, `-T`, `-N`.
- Your `~/.ssh/config` still applies, so `Host *` defaults and ProxyJump hosts named there keep working.

### Exit codes

Every exit of PenSSH's own ends with a last line on stderr that starts with `penssh: `. Without that line, the exit code belongs to the remote command (or is the 255 of `ssh`). A remote command can exit with 8 too.

| Code | Meaning |
| --- | --- |
| 0 | Done. For `ssh`, the code is the one of `ssh`. |
| 2 | Wrong arguments, or an `ssh` option PenSSH sets itself. |
| 3 | PenSSH is not running (`status`, `request`), or could not be started (`ssh`). |
| 4 | No profile with that name. |
| 5 | The `ssh` of Windows was not found. |
| 6 | The profile cannot log in: no key, or its key cannot be read. |
| 7 | `profiles.toml` cannot be read. |
| 8 | `ssh`, `request`: the key is still locked. You have to unlock it in PenSSH. |
| 9 | `ssh`, `request`: you denied the program access to the profile. |
| 10 | `ssh`: the host key was not trusted in PenSSH. |
| 11 | `ssh`, `request`: you have not answered the prompt yet. |
| 12 | `status <host>`: you must approve or unlock in PenSSH first. |

## For AI agents: status, then request, then ssh

An AI agent follows these steps. The same text is in `penssh --help`.

1. Run `penssh status web-01`.
   - Exit 0 and "web-01: ready.": connect with `penssh ssh web-01 …`.
   - Exit 12: the output says what is missing, for example "web-01: claude.exe is not allowed yet." or "web-01: key servers_ed25519 is locked." Go to step 2.
   - Exit 3: PenSSH is not running. Run `penssh open`, or ask the user to start PenSSH.
2. Run `penssh request web-01`, and tell the user in the chat to confirm in PenSSH. The command prints "penssh: Waiting for approval in PenSSH..." and waits up to 60 seconds. Exit 0: connect. Exit 11: the user has not answered yet; ask them, then run `penssh request web-01` again.
3. Run `penssh ssh web-01 <command>`.
   - Exit 8, 9 or 11: tell the user what the message says and wait for them. Do not retry in a loop.
   - Exit 10: the host key was not trusted. Ask the user to check it in PenSSH.

`penssh status` only asks a question. `penssh request` raises the same prompt that a connection would raise and then waits for you; it connects to nothing and never starts PenSSH, because you must be there to answer. For a password profile with no saved password, `request` also opens the field where you type the password.

A short example of what an agent sees:

```
> penssh status web-01
web-01: claude.exe is not allowed yet.
penssh: Run "penssh request web-01" and ask the user to confirm in PenSSH.
> penssh request web-01
penssh: Waiting for approval in PenSSH...
penssh: web-01 is ready. Connect with "penssh ssh web-01".
> penssh ssh web-01 uptime
```

`penssh status` without a host looks like this:

```
PenSSH 0.1.0 is running (process 4812).
Keys unlocked: servers_ed25519 (locks in 47 min).
Programs allowed: claude.exe for web-01 until 13:41.
ssh config: ~/AppData/Local/penssh/ssh_config (included in ~/.ssh/config)
```

## What you see in PenSSH

When a program that is not PenSSH wants to use a profile for the first time, PenSSH does four things:

- It brings the main window to the front. If Windows keeps it behind another window, or PenSSH is minimized, its taskbar button flashes.
- It shows a Windows notification with a sound, for example "claude.exe wants to log in to web-01 (deploy) — confirm in PenSSH". Clicking the notification brings PenSSH to the front. It has no buttons and no fields: you answer only in PenSSH's own window. With more than one request waiting it says "2 access requests waiting — confirm in PenSSH".
- It shows the **Access requests** dialog, one **card** for each waiting request, the oldest on top.
- `penssh ssh` prints "penssh: Waiting for approval in PenSSH..." to stderr.

![The prompt for a program that wants to log in](images/programs-1.8.png)

A card shows:

- **Program**: the name of the program, its full path, and who signed it ("Signed by …") or "Not signed".
- **Process**: the process id, when it started and its command line.
- **Started by**: the chain of programs that started it, for example `ssh.exe ← bash.exe ← claude.exe`.
- **Command**: the remote command, when the request came through `penssh ssh`.
- **Profile**: the profile and its address. For the user `root` a warning says "logs in as root".
- What it wants: "It wants to log in with the key servers_ed25519." or "It wants the password of this profile."

The buttons:

- **Deny** refuses. The same program asking for the same profile again within 60 seconds is refused without a new card.
- **Allow once** answers this request and remembers nothing.
- **Allow for 1 hour** and **Allow until PenSSH closes** let the program use the profile without asking again for that time. A grant is for one program (its path) and one profile. Allowing `claude.exe` for `web-01` does not cover `shop-staging`.

**Allow for 1 hour** is the main button. For a profile whose user is `root`, **Allow once** is the main button. No button answers when you press Enter.

If the key of the profile is locked, the card has a passphrase field and **Remember in Windows Credential Manager**, and the Allow buttons unlock the key first. A wrong passphrase shows "Wrong passphrase. Try again." For a password profile with no saved password, the card has a **Password** field and the same box. See [Keys](keys.md) for the passphrase.

Escape and the close button hide the dialog and answer nothing. The requests keep waiting. The status bar then says "1 access request waiting" with a button **Open**. Only **Deny** on a card denies.

### How long a request waits

A program waits up to 60 seconds for you. After that its command fails with the message "PenSSH is waiting for the user to approve access to web-01. Ask the user to confirm in PenSSH, then retry." (exit 11). The card stays 10 more minutes with the note "The program stopped waiting. Your answer counts for its next try." If you allow it in that time, the next try of that program works. **Allow once** then covers the next connection of that program and profile within those 10 minutes.

PenSSH keeps at most 16 requests waiting; more are refused at once.

### Grants and Lock all

Grants live in PenSSH's memory. They end when the time ends, when PenSSH closes and when you click **Lock all** in the status bar. **Lock all** also wipes every unlocked key. The status bar shows "· 1 program allowed" (or "· 2 programs allowed") while grants are active, with the buttons **Activity** and **Lock all**. The bar also shows when no key is unlocked but a program is allowed or a request waits; then it says "No key unlocked".

### Program access log

Click **Activity** in the status bar, or choose **File** > **Program access…**, to open the **Program access** dialog. It lists every grant, denial and use since PenSSH started, newest first: the time, the program, the profile, what it wanted ("key servers_ed25519", "password", "host key of web-01.example.com:22") and the result ("allowed once", "allowed for 1 hour", "allowed until PenSSH closes", "used, allowed until 13:41", "denied", "no answer", "key locked", "unlocked", "trusted", "replaced", "cancelled").

![The Program access log](images/programs-1.9.png)

The log is kept in memory, only the last 500 lines. **Clear** empties it. It never holds a passphrase or a password. Nothing in it is saved to a file.

If Windows hides the notification (you turned notifications off for PenSSH, or Do not disturb is on), the prompt still comes to the front and the taskbar button still flashes. The log then says "Windows notifications are off for PenSSH" once.

## Host keys

A **host key** is the key a server shows when you connect. You check it once, and `ssh` stores it in `~/.ssh/known_hosts` after you trust it. Programs that use `penssh ssh`, or plain `ssh` through the generated config, never ask you about a host key in the terminal. When the server is unknown or its key changed, PenSSH shows its own dialog and the program waits.

![The host key dialog for a program](images/programs-1.11.png)

The dialog starts with who is connecting, for example "claude.exe is connecting (ssh.exe ← bash.exe ← claude.exe)." Then it works like the host key dialog of the SFTP window: for a new server, **Trust and connect** (the box "Save it in ~/.ssh/known_hosts (also used by ssh.exe)" is ticked at first); for a changed key, "The server's key has changed" with **Replace the saved key**, and **Cancel** is the safe default. **Cancel**, or no answer in 60 seconds, makes the program fail with exit 10 from `penssh ssh`. The dialog stays 10 more minutes, and trusting the key then lets the next try pass. Host key dialogs need no access grant: they write only public data, and you decide.

## Password profiles

A profile with **Login with Password** works with `penssh ssh`, not with plain `ssh`. `penssh ssh` gives `ssh` the helper `penssh-askpass.exe` that sits next to the `penssh` command (in `%LOCALAPPDATA%\penssh\cli`, or next to `penssh-cli.exe` in the zip folder). If the helper is not there, `penssh ssh` says "penssh-askpass.exe was not found next to the penssh command, so password profiles cannot log in. Ask the user to start PenSSH; it updates the penssh command." and exits with 6. When `ssh` asks for the password, the helper asks PenSSH for it. PenSSH asks you first, as for a key. The password goes from PenSSH to `ssh` only through pipes between those programs. It is never an argument, an environment variable or a file. The helper answers only the prompt for a login password; it refuses host key questions, passphrase prompts and prompts to change a password.

If the saved password is wrong, the server refuses it, and PenSSH asks you again with the line "The server did not accept the password. Type it again."

A password profile needs `ssh` 8.4 or newer. With an older one, `penssh ssh` says "the ssh of Windows is older than 8.4, so it cannot ask PenSSH for passwords." and exits with 6.

## Where PenSSH keeps things

- `%LOCALAPPDATA%\penssh\ssh_config`: the generated config. It names the command `penssh-cli.exe` next to `penssh.exe` (so plain `ssh` works without `penssh` on `PATH`), the profile's key (the public part), and the agent pipe for other programs. It holds no secret.
- `%LOCALAPPDATA%\penssh\penssh-64.png`: the icon of PenSSH's Windows notifications.
- `%LOCALAPPDATA%\penssh\cli`: the copy of the `penssh` command made by **Add to PATH…** (`penssh.exe`, `penssh-askpass.exe` and the note `penssh-app.txt`). It holds no secret; the note holds a path only.
- The agent pipe for other programs is `\\.\pipe\penssh-agent-<your Windows user name>`. PenSSH's terminals use another pipe, with 16 random digits added to the name, made new at each start and never written to a file, so opening a terminal does not ask. PenSSH also uses a control pipe, `\\.\pipe\penssh-control-<your Windows user name>`, for the `penssh` command. These pipes open to your Windows account only, remote computers are refused, and the `penssh` command refuses a pipe that another account owns.
- Passwords and passphrases are in Windows Credential Manager only, as [Keys](keys.md) says.

### Remove the notification registration

Windows needs a name for the program that sends a notification. Before its first notification of a run, PenSSH writes the key `HKCU\Software\Classes\AppUserModelId\PenSSH.PenSSH` with the values `DisplayName` and `IconUri`. They hold no secret. PenSSH leaves them when it closes; Windows lists PenSSH in **Settings** > **System** > **Notifications** because of them, and you can turn notifications off there. To remove the key, run this in PowerShell or cmd:

```
reg delete "HKCU\Software\Classes\AppUserModelId\PenSSH.PenSSH" /f
```

PenSSH writes the key again the next time it needs a notification. You can also delete `%LOCALAPPDATA%\penssh\penssh-64.png`.

## The limits of the prompt

The prompt is a guard, not a wall. Please read this part.

- The program's name, path, signer and the chain of programs that started it are there so that you recognise who asks. They are not proof. A program that runs as your Windows user can start `ssh.exe` through another program, copy the name of a signed program, or read PenSSH's memory. The prompt stops programs from using a profile without you knowing. It does not stop a hostile program that runs as you.
- PenSSH cannot always tell two sessions of the same program apart. It shows the process id, the start time and the command line, but not the folder the program works in. Two conversations inside one process, or two processes started the same way at nearly the same time, look the same. When two requests come from one program, the dialog says "Two requests come from <program>. If you cannot tell which session one is, deny it and ask the program to try again."
- A saved password can be read by any program of your Windows user straight from Windows Credential Manager (entry `penssh/<profile id>`). The prompt guards typed passwords and the use of PenSSH, not saved ones.
- The folders of the portable zip and of the copy (`%LOCALAPPDATA%\penssh\cli`) can be written by you, so a program that runs as you could replace `penssh.exe` or `penssh-askpass.exe` in them with its own.
- A `penssh` command from another copy or version folder is not PenSSH's own. Its `ssh` gets none of PenSSH's notes: no exit 8 to 11 messages, no "Waiting for approval" line, and password profiles get no password.
- Unlocked keys are in PenSSH's memory only. PenSSH does not forward the agent to servers.

## Coming later

- `penssh scp`. Until then use plain `scp` after you add PenSSH's hosts to `~/.ssh/config`.
