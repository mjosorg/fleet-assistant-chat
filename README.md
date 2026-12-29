# Fleet Assistant Chat

A Home Assistant app: **chat at home, and encrypted with other houses you choose to connect to.** No central
service, no account and no open ports. Built on the open standard [Matrix](https://matrix.org).

Status: 0.4.1, MVP. Tested with four houses on one PC, each with a real Home Assistant Core. Now being tried on
real installations. The page is in English and Norwegian.

The user guide is in [DOCS.md](fleet_assistant_chat/DOCS.md).

## How it works
```
browser ─ ingress ─▶ the app ─▶ Tuwunel (only inside the app)
other house ─ https 443 ─▶ Home Assistant ─ the integration ─▶ the app ─▶ Tuwunel
```
- **The app** (Rust) serves the page, logs each HA user in to the local Matrix server and holds the keys.
  The browser only gets messages that are already decrypted, through ingress.
- **Tuwunel** is the Matrix server, as a separate process. It can only be reached inside the app.
- **The integration** only lets through the paths two Matrix servers need, and the app's own calls, on Home
  Assistant's ordinary address. It does not decide who gets access.
- **The server name** includes the port (`home.example.com:443`). Other servers then go straight there, and
  nobody needs a `/.well-known/` file.
- **The connection code** holds an address, a name and a one-time secret. The receiver calls back on the address
  it is given, so both know that the other is who it says it is, and that traffic gets through both ways.
- **Several houses in a channel** send directly to each other. Before a house joins, the house it is connected to
  vouches for it to the others (`src/guests.rs`). Houses that were away ask for themselves when they are back.
  The one that joined meanwhile fetches the list of members again, since Tuwunel could not check the signatures
  of a house that was offline.

## Security
| Threat | Measure |
|---|---|
| Unknown servers | Tuwunel only talks to connected houses and houses they vouch for, and the app turns others away before they reach Tuwunel. Matrix traffic is signed |
| Guessing a code or an access secret | 256 random bits. The code works once and expires after 24 hours. Of what others show us, only checksums are stored |
| A channel that is not encrypted | All new channels are encrypted. The app only sends unencrypted in old channels that cannot leave the box (`m.federate: false`) |
| Strangers in a public channel | Only connected houses get the list of channels, and only they can reach the server and join |
| A house that another one vouches for | Only gets Matrix traffic through, not the app's own calls. Removed when no channel is shared, and cannot come back after being disconnected without a new code |
| A house pretending to be another | Houses can only list their own users, and messages are shown with the name of the house |
| Other apps on the box | The page only answers the Supervisor (172.30.32.2), which says who the user is |
| Malicious text | Everything from others is shown as text, never as HTML, and the page cannot load anything from outside |
| Being shut out by a shared proxy | Servers that are turned away get 503, not 403 or 404 |

**Tuwunel's allowlist is marked experimental** (`allowed_remote_server_names_experimental`). Check it at every
upgrade. The app's own check stands in front of it in any case.

## Packages
The list should be short. A new package needs a good reason.

| Need | Package |
|---|---|
| Matrix client and encryption | `matrix-sdk` |
| Web server and HTTPS client | `axum`, `reqwest`, `tokio` |
| Login, codes and checksums | `hmac`, `sha2`, `getrandom`, `base64` |
| JSON and signals to Tuwunel | `serde`, `serde_json`, `libc` |

## Development
```bash
cd fleet_assistant_chat
cargo test
cargo build
export FAC_TUWUNEL=/path/to/tuwunel    # same version as in the Dockerfile
python dev/houses.py                   # four houses chatting (needs pip install homeassistant)
python dev/houses.py keep              # leave them running, and try the page at http://localhost:18400/a/kari/
```

All text is written in English. Translations of the page are in the table `NB` in `www/index.html`; a text without
a translation is shown in English.

## Later, one at a time
Notifications on the phone, files and pictures, notifications from Home Assistant, backup, deleting and editing
messages.

## License
[MIT](LICENSE). Tuwunel is Apache 2.0.
