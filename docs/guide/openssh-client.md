# Installing OpenSSH Client

Terminals opened from PenSSH run `ssh.exe`, the OpenSSH Client of Windows. It is an optional
Windows feature, so it can be missing (Windows 10 before 1809, a policy, older Windows Server).
When it is, PenSSH shows a red banner "ssh.exe was not found." at start and when you open a
terminal. SFTP windows work without it.

## Check

In a terminal run:

```powershell
ssh -V
```

A version line such as `OpenSSH_for_Windows_9.5p1` means it is installed.

## Install

- Click **Install OpenSSH Client** in the banner. Windows asks for permission (UAC) and runs
  `dism.exe` in a console window; this can take a minute or more. When it ends, the banner closes
  and a green note says "OpenSSH Client is installed." If it fails, the banner gives the reason
  and **Try again**.
- Or by hand: Settings > System > Optional features > Add a feature > OpenSSH Client.
- Or in an admin PowerShell:

```powershell
Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0
```
