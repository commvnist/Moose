# Security policy

## Reporting a vulnerability

Report a vulnerability privately, through GitHub's private vulnerability
reporting: open
[a new security advisory](https://github.com/commvnist/ComVOIP/security/advisories/new)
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

Fixes go into `main` and the next release. Self-hosted servers get them
with `install.sh --update` (see [docs/self-hosting.md](docs/self-hosting.md));
releases and how to check their signatures are in
[docs/releases.md](docs/releases.md).

No signed desktop or Android builds are published yet; see the
[README](README.md). The project's own review of its security, with the
issues it knows of and has not fixed, is in
[docs/security](docs/security/).
