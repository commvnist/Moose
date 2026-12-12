# Hosting a ComVOIP server

You need a Linux server with Docker (with Compose) and a domain name whose
DNS record points at it, with ports 80 and 443 open, and TCP 7881 and UDP
7882 for calls. Then run:

```sh
curl -fsSL https://raw.githubusercontent.com/commvnist/ComVOIP/main/deploy/install.sh | sudo sh -s chat.example.org
```

It checks that `chat.example.org` reaches this machine, starts the server
with HTTPS, and prints a link. Open the link to become the server's owner.
If something is missing (Docker, DNS, a free port), it says what and stops
before starting anything.

Calls go to the address the domain points at when the server is installed,
kept as `COMVOIP_PUBLIC_IP` in `/opt/comvoip/.env`. If the domain's DNS goes
through a proxy (such as Cloudflare's), or the server's address changes,
give its own public address: `curl … | sudo COMVOIP_PUBLIC_IP=203.0.113.7 sh -s chat.example.org`
when installing, or `sudo COMVOIP_PUBLIC_IP=203.0.113.7 sh /opt/comvoip/install.sh --update`
afterwards.

The link works once. Until someone opens it, running the same command again
prints a new one.

## Updating

```sh
sudo sh /opt/comvoip/install.sh --update
```

or run the `curl … | sudo sh -s -- --update` form of the command above.

## Where things live

Everything is in `/opt/comvoip`: `compose.yaml`, `Caddyfile`, `livekit.yaml`,
and `.env` with the generated database password and LiveKit key (readable
only by root). The data is in
Docker volumes: `comvoip_postgres` holds the server's database,
`comvoip_media` the files members attach, and `comvoip_caddy_data` its HTTPS
certificates. Back up `comvoip_postgres` and `comvoip_media` together, so a
restore brings messages back with their files. Messages and files are
end-to-end encrypted: the server can't read them.

## Files

Members can attach files of up to 100 MB. To change that, set
`COMVOIP_MAX_FILE_MB` in `/opt/comvoip/.env` and run the update command.
All files together are capped by `COMVOIP_MEDIA_MAX_GB`, which the installer
sets to half the disk space free when it installs (or on the first update
that brings attachments), so files never fill
the disk the database needs. Once the cap is reached, members are told the
server is out of space for files, and text keeps working. To allow more
(after adding disk space, say), raise it in `.env` and run the update
command; the installer keeps the value you set.

## More capacity

To spread the load over several server processes, set `COMVOIP_PROCESSES=2`
(or more) in `/opt/comvoip/.env` and run the update command. They share
events through Valkey, and updates keep the count.

Channels whose readers are the same people share one encryption group, so
someone joining is added once rather than once per channel. Should that
ever need turning off, set `COMVOIP_GROUP_MODE=per-channel` in `.env` and
run the update command; apps then give each channel a group of its own
again.
