# Security policy

## Reporting a vulnerability

Report a vulnerability privately, through GitHub's private vulnerability
reporting: open
[a new security advisory](https://github.com/commvnist/Moose/security/advisories/new)
(the repository's **Security** tab, **Report a vulnerability**). Only the
maintainers see it. Please don't open a public issue, pull request or
discussion for it.

Say what is affected (the server, the web app, the desktop or Android app,
the installer, a release file), the version or commit, and how to
reproduce it. A proof of concept against your own server is welcome;
please don't test against servers other people run.

The fix is worked on in the advisory's private fork, and the advisory is
published with the release that fixes it, crediting you unless you'd
rather not be named.

## What is supported

Fixes go into `main`; only its newest state is supported. No release is
published yet, neither signed files nor a server image nor apps. A
self-hosted server gets a fix by building `main` again and updating to it
([docs/self-hosting.md](docs/self-hosting.md#updating)), and an app by
building it again. How releases will be signed is in
[docs/releases.md](docs/releases.md).

The project has reviewed its own security. Fixes are listed under
Security in [CHANGELOG.md](CHANGELOG.md); some findings are still open.
