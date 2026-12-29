# Fleet Assistant Chat

En Home Assistant-app: **chat i huset, og kryptert med andre hus du kobler deg til selv.** Ingen sentral
tjeneste, ingen konto og ingen åpne porter. Bygd på den åpne standarden [Matrix](https://matrix.org).

Status: 0.3.0, MVP. Testet med fire hus på én PC, hvert med ekte Home Assistant Core. Prøves nå på to ekte
installasjoner.

Bruksanvisningen ligger i [DOCS.md](fleet_assistant_chat/DOCS.md).

## Slik virker den
```
nettleser ─ ingress ─▶ appen ─▶ Tuwunel (bare inne i appen)
annet hus ─ https 443 ─▶ Home Assistant ─ integrasjonen ─▶ appen ─▶ Tuwunel
```
- **Appen** (Rust) viser siden, logger hver HA-bruker inn på den lokale Matrix-serveren og holder nøklene.
  Nettleseren får bare ferdig dekrypterte meldinger gjennom ingress.
- **Tuwunel** er Matrix-serveren, som en egen prosess. Den er bare tilgjengelig inne i appen.
- **Integrasjonen** slipper bare stiene to Matrix-servere trenger, og appens egne kall, gjennom Home
  Assistants vanlige adresse. Den bestemmer ikke hvem som får tilgang.
- **Servernavnet** har porten med (`hjemme.eksempel.no:443`). Da går andre servere rett dit, og ingen trenger
  en `/.well-known/`-fil.
- **Koblingskoden** inneholder adresse, navn og et engangsord. Mottakeren ringer tilbake på adressen den får,
  så begge vet at den andre er den den sier, og at trafikken kommer fram begge veier.

- **Flere hus i en kanal** sender direkte til hverandre. Før et hus blir med, går det huset det er koblet til, god
  for det hos de andre (`src/guests.rs`). Hus som var borte da, spør selv når de er tilbake. Den som ble med
  imens, henter medlemslisten på nytt, siden Tuwunel ikke kunne sjekke signaturene til et hus uten nett.

## Sikkerhet
| Fare | Tiltak |
|---|---|
| Fremmede servere | Tuwunel snakker bare med tilkoblede hus og hus de går god for, og appen avviser andre før de når Tuwunel. Matrix-trafikk er signert |
| Gjetting av kode eller tilgang | 256 tilfeldige bit. Koden virker én gang og går ut etter 24 timer. Bare sjekksummer av det andre viser oss, lagres |
| En kanal som ikke er kryptert | Alle nye kanaler er kryptert. Appen sender bare ukryptert i gamle kanaler som ikke kan forlate boksen (`m.federate: false`) |
| Fremmede i en offentlig kanal | Bare tilkoblede hus får listen over kanaler, og bare de kan nå serveren og bli med |
| Et hus som et annet går god for | Får bare Matrix-trafikk gjennom, ikke appens egne kall. Fjernes når ingen kanal er felles, og kan ikke komme tilbake etter en frakobling uten ny kode |
| Et hus utgir seg for et annet | Hus kan bare oppgi sine egne brukere, og meldinger vises med navnet på huset |
| Andre apper på boksen | Siden svarer bare Supervisor (172.30.32.2), som sier hvem brukeren er |
| Skadelig tekst | Alt fra andre vises som tekst, aldri som HTML, og siden kan ikke hente noe utenfra |
| Utestenging hos en felles mellomtjener | Avviste servere får 503, ikke 403 eller 404 |

**Tuwunels godkjenningsliste er merket eksperimentell** (`allowed_remote_server_names_experimental`). Sjekk den ved
hver oppgradering. Appens egen kontroll står uansett foran.

## Pakker
Listen skal være kort. En ny pakke trenger en god grunn.

| Behov | Pakke |
|---|---|
| Matrix-klient og kryptering | `matrix-sdk` |
| Webserver og HTTPS-klient | `axum`, `reqwest`, `tokio` |
| Innlogging, koder og sjekksummer | `hmac`, `sha2`, `getrandom`, `base64` |
| JSON og signal til Tuwunel | `serde`, `serde_json`, `libc` |

## Utvikling
```bash
cd fleet_assistant_chat
cargo test
cargo build
export FAC_TUWUNEL=/sti/til/tuwunel    # samme utgave som i Dockerfile
python dev/houses.py                   # fire hus som chatter (krever pip install homeassistant)
python dev/houses.py keep              # la dem stå, og prøv siden på http://localhost:18400/a/kari/
```

## Senere, én om gangen
Varsler på telefonen, filer og bilder, varsler fra Home Assistant, backup, slette og rette meldinger.

## Lisens
[MIT](LICENSE). Tuwunel er Apache 2.0.
