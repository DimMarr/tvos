# 0019: Jellyfin

## Decision

Jellyfin is a system app that browses a Jellyfin server and plays its
films and shows with the system's player.

- **The app** is `tvos-app-jellyfin` (`src/apps/jellyfin`): the focus rules
  (an `App`, decision 0018), the server's API and the saved session. The
  shell draws it (`src/ui/jellyfin.slint`) and runs its requests on worker
  threads (`app/jellyfin_view.rs`); an answer to a question that is no
  longer asked is dropped.
- **Direct play only.** The player gets the original file
  (`/Videos/<id>/stream?static=true`). What the box can't decode is
  refused with the player's usual message; nothing is transcoded.
- **`tvos-http`** is the one HTTP client: `ureq` with rustls and the Mozilla
  roots compiled in. FFmpeg stays built without network and reads
  through our own AVIO (`tav_io`), with no protocol allowed behind it, so a
  playlist served as a film can't open local files or other hosts.
- **The stream** is read ahead by a thread (24 MiB ahead, 8 MiB kept
  behind) and reconnects where it was after a stall. Stopping cancels it at
  once, also while it waits for the network. It asks for byte ranges to
  seek, and a read that fails is an error, not the end of the film.
- **The token** travels in the `Authorization` header only, never in a
  URL: URIs are logged and shown in the information panel. Commands to the
  player are no longer logged, because they carry it. The session
  (`jellyfin.json` on the data partition) is mode 0600 and holds the token,
  never the password. Signing out revokes it on the server.
- **Addresses.** One typed without a scheme is tried with HTTPS first, then
  HTTP (8096 when no port was given), but HTTP only for a host of the home
  network: elsewhere, blocking HTTPS would be enough to be sent the
  password in the clear, so it takes a typed `http://`. HTTP is allowed,
  since most home servers have nothing else, and the sign-in page says
  "Not encrypted".
- **Signing in** is two steps, with the next thing to do focused. Where the
  server has Quick Connect on, "Use your phone" shows a code to enter there
  (asked about every 2 s, for 10 minutes at most) and nothing is typed on
  the TV; cancelled late, the session made for it is revoked. An address or
  a name that failed is corrected, not typed again; a local one on another
  port offers 8096. An address copied from a browser works as it is.
- **Several servers** are kept, each with its own sign-in (one user each).
  Changing server signs out of nothing, and one being added replaces the
  one in use only once it answers. Signing out and removing a server ask
  first, with Cancel focused.
- **The logo** is adapted from Jellyfin's (CC BY-SA 4.0, see
  `assets/apps/README.md`). It fills the app's tile, which is art an app
  may have instead of an icon on its colour.
- **Resuming** uses the server's position. The box reports start, progress
  (every 10 s and on pause) and stop in order, from one thread. Until the
  player has reached the resume point, that point is what is reported, so
  stopping early doesn't lose the place. A title played to its end is
  reported at its full length and becomes watched.
- **Search** is the server's, so it finds titles not loaded yet. Its section
  has a bar that opens the system's keyboard; the films and shows found
  share one grid, best match first. It asks once the text is confirmed,
  since the keyboard covers the screen, and is forgotten when the app is
  opened again.
- **Memory.** Libraries load 100 items at a time as focus nears the end;
  posters load for what is on screen, decode under limits and 80 are kept.

## Not done

Transcoding, searching episodes or people, server discovery, several users of one server,
external subtitle files, music and live TV, choosing between versions of a
film, next-episode autoplay. The box has no NTP client: HTTPS certificates
are checked against the hardware clock, so a box whose clock is wrong can
only use HTTP. A certificate signed by a private authority is refused.
Either way the app says the certificate isn't accepted, and doesn't advise
typing `http://`.
