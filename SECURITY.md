# Security policy

## Reporting a vulnerability

Please **do not** report security vulnerabilities through public issues, discussions or pull requests.

Use GitHub's private vulnerability reporting on this repository:

1. Open the repository's **Security** tab.
2. Select **Report a vulnerability**.
3. Describe the issue, affected version(s), and reproduction steps or a proof of concept.

If private reporting is not available, open a minimal public issue asking the maintainer for a private contact channel — without disclosing details of the vulnerability.

## What to expect

- This is a volunteer-maintained project, so responses may take a few days.
- We will acknowledge the report, investigate, and keep you updated on the fix and disclosure timing.
- Please give us a reasonable opportunity to fix the issue before publicly disclosing it.

## Scope

SAQR runs as an ordinary user with standard permissions. It does not listen on network ports, does not make outbound network connections, and does not install services, drivers or scheduled tasks. Areas of particular interest:

- **Privilege handling.** SAQR should never request elevation or modify processes running as a different user or at a higher integrity level.
- **Path and handle validation.** Restores must verify process identity, thread identity and handle reuse before acting; records in `saqr-lowered.txt` must never allow acting on an unrelated thread.
- **Local files and named pipes.** Studio and the controller validate the sibling process identity and path. Malicious local files placed beside the executable (`games.txt`, `workers.txt`, `desktop.txt`, runtime state) should not be able to escalate privileges or cause SAQR to act outside its documented rules.
- **Storage cleanup.** Cleanup must stay within its documented cache types, age, size and path checks, and must not follow links or delete files outside its allow-list.

## Supported versions

Security fixes are made against the latest released version. The current public preview is **v0.37.2**.
