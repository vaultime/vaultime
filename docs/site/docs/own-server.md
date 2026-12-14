# Your own server

Cloud backup runs on a Vaultime server that you set up, for yourself or for you and your friends. It runs on a rented server or on a NAS at home, anywhere Docker runs, on x86 and 64-bit ARM machines alike. Nobody runs a server for you, and everyone sets one up the same way.

> [!NOTE]
> Cloud backup is optional. Vaultime works fully without it, and a [sync folder](backups.md#sync-folder) or [Devices at home](backups.md#devices-at-home) bring your play to your other devices without any server.

## What you need

- A machine that runs Docker with Docker Compose 2, such as a small rented Linux server or a NAS. `docker compose version` shows the version. `compose.yaml` reads its settings from `.env` in its folder, so a container app that keeps settings elsewhere needs that file there too.
- An address that reaches it over https, such as `vaultime.example.com`, or a machine at home that answers with [its own certificate](#at-home-without-an-address-of-its-own). Vaultime talks to servers over https only, and over plain http only to a server on the same PC.

## Set it up

1. Download [compose.yaml](https://github.com/vaultime/vaultime/releases/latest/download/compose.yaml) and [env.example](https://github.com/vaultime/vaultime/releases/latest/download/env.example) of the newest release into a folder of their own on the machine. Docker takes the server image of the newest release by default, so they match it.
2. Copy `env.example` to `.env`. Fill in each of the four secrets with a random value of its own, made with `openssl rand -hex 32`, and pick a sign-up code for `VAULTIME_SIGNUP_CODE`, 8 to 256 characters, such as three words of your choice. Set `VAULTIME_OPEN_SIGNUPS` to `true`, as the server takes no accounts until you do.
3. Start the server in one of the three ways below.
4. In Vaultime, turn on **Use cloud backup** under Settings, Cloud backup. On the Cloud page, type the address under **Your server**, pick **Connect** and create your account with the sign-up code.

### On a machine of its own

Set `VAULTIME_DOMAIN` in `.env` to the address players type in Vaultime. With ports 80 and 443 free and the address pointing at the machine, run `docker compose --profile caddy up -d`. Caddy answers in front of Vaultime and gets a certificate for the address by itself. If Docker Compose says that `caddy-address` did not complete, `VAULTIME_DOMAIN` is missing, as `docker compose logs caddy-address` says. The containers take their addresses from the range `172.16.231.0/24`, and `compose.yaml` says what to change if your network uses it.

### Behind a reverse proxy

Behind a reverse proxy you already run, such as the one of your NAS, run `docker compose up -d` and point the proxy at `http://127.0.0.1:8080`. The server speaks HTTP/1.1 there, so a proxy set up to pass requests on as HTTP/2 without TLS (h2c) has to pass them on as HTTP/1.1. `VAULTIME_PORT` in `.env` picks another port. On a NAS, its container app takes the two files as a project, and its reverse proxy with a certificate gives the server its https address.

The server counts renewals of a sign-in by the sign-in, a phone that joins by QR code by its code, and the password a signed-in device proves before a change by that device's sign-in, each once it checked out, so no flood from anywhere holds up a device that is signed in. It counts its limits on sign-ins and sign-ups per player address, for a player on IPv6 by the first 56 bits of the address, the block a home usually gets. Once one of these limits holds 80,000 addresses at once, a new address counts with others of its networks, the narrowest the limit counts already or has room for: for IPv6 its first 64, 48 or 32 bits, behind a proxy 48 or 32, for IPv4 its first 24, and else its first 16 bits, for which every limit keeps a place. So no flood of addresses goes uncounted. While one fills a limit, a new address of another network counts with the rest of its network, as players behind one address always do, and a right password or recovery key takes back the try it counted at the account's name, so only wrong ones use up the tries at a name that a network shares, while the limit on all sign-in requests of an address counts right ones too. Behind a proxy it takes that address from `X-Forwarded-For`, but only from a proxy listed in `VAULTIME_TRUSTED_PROXIES`, as anyone else could make the header up. It reads the header from its end, where each proxy adds the address it took the request from, past the addresses of listed proxies, and takes the first that is none of them. So list only addresses that proxies alone use, never a range a player may come from, such as your network at home, a tailnet or a range of a CDN that also carries other sites, as a player seen at a listed address could put any address before it. Behind a chain of proxies, list each of them, and have each proxy trust the one in front of it, as a proxy replaces the header of one it does not trust. The Caddy of `--profile caddy` trusts no proxy in front of it, so a CDN goes in front of a proxy you set up to trust it, not in front of that Caddy. `compose.yaml` lists the Caddy of `--profile caddy`. A proxy on this machine reaches the server from Docker's gateway, so add `VAULTIME_TRUSTED_PROXIES=172.16.231.1` to `.env`, which is safe while the port stays on `127.0.0.1`. List a proxy on another machine, such as one of Tailscale, by its address, or several apart by commas. The proxy has to add the address of each player to that header, as Caddy, nginx with `$proxy_add_x_forwarded_for` and the proxies of NAS systems do. Without a listed proxy, all players count as the proxy's one address and share its limits. The Caddy of `--profile caddy` sees every player that reaches it over IPv6 under one address of Docker's, as Docker hands those connections to the containers' network, which has IPv4 only, until you [turn on IPv6](#ipv6) for that network. Under Docker Desktop, as on Windows or a Mac, and rootless Docker in its default setup, it sees all players under one address whatever the network. Those players share the limits of one address. Under Docker on Linux, a `VAULTIME_DOMAIN` without an IPv6 address, an AAAA record, also has every player reach Caddy over IPv4 and count apart. Connections from a listed proxy count apart, under the proxy's own limits. Any other address that reaches the port, as when it is published beyond this machine for a proxy elsewhere, gets the same limits on connections as a server with [its own certificate](#at-home-without-an-address-of-its-own): at most 32 of one address and 512 in all, a new one closing one of the network with the most.

### At home, without an address of its own

A server only your home network reaches has no address a certificate authority signs. Set `VAULTIME_OWN_CERTIFICATE=true` and `VAULTIME_LISTEN=0.0.0.0` in `.env` and run `docker compose up -d`. The server then answers over https itself, with a certificate it makes once and keeps with the backups. `docker compose logs server` shows the certificate's fingerprint. Players type the machine's address with the port, such as `192.168.1.20:8080`. As devices reach it with no proxy in front, it closes a connection whose handshake takes over ten seconds and one that sends and receives nothing for three minutes. It takes at most 32 connections of one address at once, at most 8 of them in their handshake, and closes further ones of that address right away, so a device that floods it from its address does not keep the other devices out. In all it holds at most 512 connections and works on at most 256 handshakes. At the limit of handshakes each new connection closes a handshake of the network with the most. At the limit of connections it closes a connection without a request in flight, one in its handshake, one that waits for its next request or one still sending the head or the body of a request, of the network with the most such connections, as a request counts as in flight only once its body came whole, an upload once it holds the account's turn to upload: of the networks of its first 16 bits the one with the most, in it the one of its first 32 bits with the most for IPv6 or of its first 24 for IPv4, and so on down to the address, and there its oldest. A connection that carried the request of a signed-in device goes only once no other is left, and then the oldest of the account that holds the most. So a flood from one network, however many addresses it takes, closes only its own connections, one from anywhere never closes those of signed-in devices, and one that signs in closes those of its own account first. It never closes a request in flight for a new connection: while every connection has one, it closes the new connection instead, until one of them ends, which the [deadlines](#limits) of each request see to. So no flood from your network uses up the machine, and an upload or a download goes on through it. These limits count each address the server sees alone, IPv6 ones too, and so do those on sign-ins and sign-ups while the server has room for them, as above. With `VAULTIME_LISTEN=0.0.0.0`, Docker publishes the port on the machine's IPv4 addresses only, so devices reach the server over IPv4, and under Docker on Linux, not rootless, each device counts apart. Docker Desktop, as on Windows or a Mac, and rootless Docker in its default setup show the server every device under one address. Devices under one address share its limits, so one that opens too many connections at once keeps the others out until some of them end.

When you pick **Connect**, Vaultime shows the fingerprint of the certificate the server answered with. Pick **Trust this certificate** only if it is the same as the one in the log. Each device asks once, and from then on it trusts that one certificate for that address and no other. On Android 17 and later, a phone first asks for Nearby devices, which Android needs before an app reaches a device at home, also one at a global IPv6 address in the phone's own network. If you delete the certificate's folder, the server makes a new one, and every device has to sign out and connect again to trust it. Connect then says that the certificate changed since you trusted it. If you did not delete the folder, do not trust the new one, as another device may answer in your server's place.

### IPv6

The containers' network has IPv4 only, as Docker refuses a network with IPv6 on a machine whose system has IPv6 turned off. On a machine with IPv6, turn it on, so Caddy sees the address of each player who comes over IPv6. Add `enable_ipv6: true` under `backend:` at the end of `compose.yaml`, so that it reads:

```
networks:
  backend:
    enable_ipv6: true
    ipam:
      config:
        - subnet: 172.16.231.0/24
          ip_range: 172.16.231.128/25
          gateway: 172.16.231.1
```

Then run `docker compose --profile caddy down` and `docker compose --profile caddy up -d`, as Docker changes a network only when it makes it anew. Docker 27 and later pick an IPv6 range for it by themselves, and `docker version` shows the version under Server. An older Docker needs a range of your own as one more line under `config:`, such as `- subnet: fd5a:7c1e:9b3d:1::/64`. It also hands on the addresses of players who come over IPv6 only with `"experimental": true` and `"ip6tables": true` in `/etc/docker/daemon.json`, after a restart of Docker such as `sudo systemctl restart docker`. Keep a range of your own private, starting with `fd` like those Docker 27 picks, so that Caddy still reaches the server over IPv4, from the address `VAULTIME_TRUSTED_PROXIES` names. A server with its own certificate needs none of this, as its port takes IPv4 only. Docker Desktop and rootless Docker in its default setup still show every player under one address. A `compose.yaml` downloaded anew needs the lines again.

## Accounts for friends

Send a friend the address of the server and the sign-up code. While `VAULTIME_OPEN_SIGNUPS` is `true`, anyone with the code can create an account, so sign-ups can stay open. If the code reaches the wrong people, change it and run `docker compose up -d` again. Accounts that exist keep working, and the code never signs anyone in.

The code has to match exactly, capitals included. Use letters, digits, dashes and spaces, as Docker Compose reads `$` and `#` in `.env` itself. The server reads the code only from `.env`, never logs it and tells the Cloud page only that it needs one. Wrong codes count toward the limit of sign-up and sign-in requests per address, and the server takes at most 100 wrong codes from all addresses together within a day of the first wrong one. After that it takes no code, the right one neither, until that day is over, and the Cloud page says how long to wait. So pick words that are not easy to guess. To let sign-ups in again sooner, run this in the folder of the server:

```
docker compose exec db psql -U vaultime -c "DELETE FROM cloud_sign_up_code_failures"
```

To take no more than a set number of accounts, add `VAULTIME_MAX_ACCOUNTS=4` with your number to `.env` and run `docker compose up -d` again. Once that many accounts exist, the server takes no new ones even with the right code, and the Cloud page says so. Accounts that exist keep working.

Without a code, anyone who reaches the server can create an account, and the server warns about that when it starts. Addresses with https are listed publicly as soon as they get a certificate, so a server is found even if you never share its address. Set `VAULTIME_OPEN_SIGNUPS` to `false` and run `docker compose up -d` again to take no new accounts at all. The Cloud page then says that the server takes no new accounts, and everyone who has one keeps signing in.

Each account encrypts its backups with its own key, which only the account's devices open, with the account's password or, on a phone added by QR code, with the key a signed-in PC sealed for it. You cannot read your friends' backups, and they cannot read yours.

To lock an account, run this in the folder of the server. Its devices can then neither sign in nor back up, and a change one of them began before is refused. Set it back to `active` to let the account in again.

```
docker compose exec db psql -U vaultime -c "UPDATE cloud_accounts SET access_state = 'locked' WHERE username = 'friend'"
```

A player deletes their own account from a signed-in device with their password. To delete an account yourself, with its devices and backups, run this instead. The database notes the deleted account, and the server removes the folder of its backups and artwork when it starts and every hour. It never removes a folder whose account it did not see go, so a database set up anew costs no backups. In the folder of an account it knows, it removes only the files of uploads that never finished and those its database noted as it removed their backup or image, and its log counts the other files no row names and names the first few. So no file goes only because a database restored from an older dump does not name it, and a newer dump lists those backups again. The database also notes the file of an image that comes in, until it saved the image, so a dump taken in between removes that one image's file once restored, and the device uploads it again at its next backup. A backup that was still coming in when the dump was taken counts as an upload that never finished once restored, so its file goes too, and the PC's next backup takes its place.

```
docker compose exec db psql -U vaultime -c "DELETE FROM cloud_accounts WHERE username = 'friend'"
```

## Limits

Every account gets the same limits, so that no account can fill the server. Add a line to `.env` to change one, then run `docker compose up -d` again.

| Setting | Default |
| --- | --- |
| `VAULTIME_MAX_ACCOUNT_BYTES` | 1 GiB for the backups and artwork of an account, each image at least 4 KiB, past which older ones make room, first those that free the most, also at the start after an update that counts more, `1073741824` |
| `VAULTIME_MAX_COMPLETE_BACKUPS_PER_ACCOUNT` | 30 backups, past which older ones make room, first those of the device with the most, at most `100` |
| `VAULTIME_MAX_BACKUP_BYTES` | 512 MiB for one backup, `536870912` |
| `VAULTIME_MIN_BACKUP_INTERVAL_SECONDS` | 15 minutes between two backups of a PC, `900` |

A new backup comes in before older ones make room for it, so an account can briefly take its storage and about two backups more, 2 GiB in all with the defaults. Plan the disk for that. While the server cannot remove the old backups of an account, its log says why, and the account takes new ones up to 150 in all and then waits for the hourly cleanup.

A request has deadlines too, so that no device holds a connection by sending or reading a byte now and then. The server closes a connection when the head of its next request has not come whole within 30 seconds of the connection's start, after the handshake with the server's own certificate, or of the answer before, and within five minutes behind a reverse proxy, which keeps its connections open longer for the next request. The body of a request and an answer may each pause for two minutes at most, and once their first minute passed they have to have moved, at every moment, what the time since that minute takes at 8 KiB a second. So one that trickles ends right after its first minute, while a slow line finishes whatever their size. A request that comes before a sign-in, as to sign up, sign in or join a phone, may bring at most what the largest of them takes, a phone's join of about 41 KiB. An upload of a backup or an image keeps the same pace, so a large backup goes up over a slow line too. An account may have 16 requests running at once, and the server asks a further one to try again in ten seconds, so one account cannot hold the connections all players share. These deadlines are not settings.

## Updates

`docker compose pull` and then `docker compose up -d` bring the newest server. It updates its database by itself when it starts. For 0.8, download `compose.yaml` and `env.example` anew first, as above, and keep your `.env`: the server now takes a player's address from a proxy only when `VAULTIME_TRUSTED_PROXIES` lists it, which the new `compose.yaml` does for its Caddy. Behind a proxy of your own on this machine, add `VAULTIME_TRUSTED_PROXIES=172.16.231.1` to `.env`. Until the proxy is listed, every player counts as its one address, so one player's tries hold up everyone, and the server's log says so. Update the server before the apps, as Vaultime 0.8 and later turn away a server older than 0.8. A server of 0.8 needs a fourth secret, so add `VAULTIME_HASH_SECRET` to `.env` first, with a value of its own from `openssl rand -hex 32`. Until it is there, Docker Compose and the server refuse to start and say so. The server also refuses to start while `VAULTIME_ACCESS_TOKEN_SECRET`, `VAULTIME_REFRESH_TOKEN_PEPPER` and `VAULTIME_HASH_SECRET` do not each have a value of their own. A server of 0.8 keeps the backups of Vaultime 0.7, but an app of 0.7 no longer makes an account there, backs up to it or restores from it and says to update, so update the apps soon after. To stay on one version, set `VAULTIME_VERSION` in `.env`, and take `compose.yaml` and `env.example` from that version's release on [GitHub](https://github.com/vaultime/vaultime/releases). A server that ran 0.8 does not go back to 0.7, as its database names accounts by username from then on.

## Backups of the server

Everything on the server comes from the PCs. Each PC keeps its whole history and uploads a new backup once something changed, so a lost server costs only the accounts: create them again and each PC uploads anew. To keep a copy of the server anyway, stop it with `docker compose stop`, copy the Docker volumes `vaultime_db` and `vaultime_backups` and keep `.env` with them. The database opens only with the password in it, a new `VAULTIME_REFRESH_TOKEN_PEPPER` signs every device out, and a new `VAULTIME_HASH_SECRET` starts the counts of wrong passwords over. Change that secret only if it leaked, as a new one also changes what the server makes up for names without an account, which tells anyone who asked for a name before that it has none.

The server does not run as root. The volumes in `compose.yaml` need nothing, but a folder of your own mounted at `/data` instead has to belong to user and group 10001, for example with `chown -R 10001:10001` on it, or every upload fails.

## What the server sees

The server and whoever runs it see what [Backups](backups.md#what-the-server-sees) lists: usernames, the PCs of each account, the padded size of each backup and image and when it arrived, which images each backup uses and so how many it holds, and the number of the newest [ledger](ledger.md) entry in each backup, which grows with every session and every five minutes a game runs, so it tells roughly how much was played between two backups. It never sees games, sessions or artwork.

Its log, which `docker compose logs server` shows, names no address of a device. `compose.yaml` has Docker keep the log of each container in at most three files of 10 MiB and drop the oldest lines past them, so no log fills the disk. A connection that ends while a request comes in or waits for its answer leaves a warning there, as does one whose answer came before the rest of its request, and so does a failed handshake with the server's own certificate, so a request that got lost on the way shows whether it reached the server. A device that turns the certificate down because its player has not trusted it yet only leaves a note. As devices can cause these lines at will, each kind comes once as it happens and then at most once a minute, as a line that says how many came in the past minute.
