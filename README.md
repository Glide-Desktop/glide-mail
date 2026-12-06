# Glide Mail

Native mail client for the Glide desktop, built with `glide-sdk` and Meridian.

## Current status

Early development: import local RFC 822 / `.eml` files using the file chooser.
Messages are stored locally in `$XDG_DATA_HOME/glide-mail/mail.sqlite3`
(or `~/.local/share/glide-mail/mail.sqlite3`), with private filesystem
permissions. The database is not encrypted. Imported files are copied, not moved;
identical files are imported only once. Inbox and archive survive restarts.
The sidebar offers unified mailboxes and a separate local account with its own
folders. Existing local messages migrate into that account automatically.
Messages are displayed as plain text; HTML, remote images, scripts, links and
attachments are not rendered or executed. Nothing is uploaded or sent.

Google and Microsoft sign-in, IMAP/SMTP, persistence, background sync,
notifications, composing, and a full HTML mail renderer are not implemented
yet. This is not ready to replace a mail client.

```sh
cargo run -p glide-mail
cargo test -p glide-mail
```

The [interactive design prototype](design/glide-mail.html) demonstrates planned
flows and uses fictional messages; its provider sign-in is not functional.
