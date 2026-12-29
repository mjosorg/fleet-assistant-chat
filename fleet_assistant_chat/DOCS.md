# Fleet Assistant Chat

Chat med dem du bor med, og med andre hus du velger å koble deg til. Meldingene ligger hos dere, ikke hos
en sentral tjeneste.

## Kom i gang
1. Sett **Navn på huset** og **Ekstern adresse** i appens konfigurasjon. Adressen er den du bruker til Home
   Assistant utenfra, for eksempel `https://hjemme.eksempel.no`. Ingen porter skal åpnes.
2. Legg inn integrasjonen, som slipper andre hus fram til appen: kopier mappen
   `custom_components/fleet_assistant_chat` fra repoet til `/config/custom_components/`, start Home Assistant
   på nytt, og velg **Innstillinger → Enheter og tjenester → Legg til integrasjon → Fleet Assistant Chat**.
3. Start appen og åpne **Chat** i menyen. Siden sier fra om adressen virker. Velg **Start chatten**.

**Adressen kan ikke byttes etterpå.** Den er en del av alle brukernavnene.

Skal dere bare chatte i huset, kan du hoppe over punkt 2.

## Kanaler
| | Hvem ser den | Lagring |
|---|---|---|
| **# Offentlig** | Alle i huset, og i husene dere er koblet til, kan finne den og bli med | Kryptert, på boksen til hvert hus som er med |
| **🔒 Privat** | Bare de som er invitert, også fra andre hus | Kryptert, på boksen til hvert hus som er med |

Velg **Finn kanaler** for å se de offentlige kanalene. Offentlig betyr aldri åpen for internett, bare for hus
dere selv har koblet til. Kobler dere til et nytt hus, kan også de som bor der, bli med.

Den som blir med i en kanal, kan ikke lese det som ble skrevet før.

Offentlige kanaler laget før 0.2.0 er merket «Bare dette huset». De forlater aldri boksen og er ikke kryptert.

## Koble til et annet hus
Velg **Andre hus → Lag koblingskode** og send koden til den andre, som limer den inn hos seg. Koden virker én
gang, i 24 timer.

**Det holder å være koblet til ett av husene i en kanal.** Når noen hos deg blir med i kanalen, går det huset god
for dere hos de andre, og alle husene sender direkte til hverandre. De andre står da under **Andre hus** med hvem
som gikk god for dem. De ser bare kanalene dere har sammen, ikke hvem andre som bruker chatten eller hvilke andre
kanaler dere har. Du kan koble dem fra når som helst.

- Begge husene må ha integrasjonen og kunne nås utenfra.
- Folk kan inviteres når de har åpnet appen én gang.
- Er et hus uten nett, kommer meldingene fram når det er tilbake. Det kan ta noen minutter.
- Blir et nytt hus med mens et annet er uten nett, finner de to hverandre et par minutter etter at det andre er
  tilbake. Det som skrives i de minuttene, kan mangle hos det nye huset.

## Dette bør du vite
- **Ingenting er med i Home Assistant-backupen.** Ryker boksen, eller avinstalleres appen, er meldinger, nøkler
  og koblinger borte. Etter en gjenoppretting må chatten startes og husene kobles sammen på nytt.
- **Nøklene ligger på boksen.** En som har full administratortilgang til selve boksen, kan lese meldingene.
- **Kanalnavn, hvem som er med og når det skrives, er ikke kryptert** mellom husene. Går Home Assistant-adressen
  din gjennom en mellomtjener, kan den som driver den, se dette, men ikke meldingene.
- Hus du er koblet til, ser navnene på dem som bruker chatten hos deg, og kan bli med i de offentlige kanalene.
- Et hus du er koblet til, kan slippe nye hus inn i kanaler dere har sammen. Alle i kanalen ser hvem som blir med.
- **Alle som har appen i menyen**, kan koble til og fra andre hus.
- Det du har sendt til et annet hus, ligger der også etter at dere har koblet fra.
- Appen har ingen varsler på telefonen ennå. Du må åpne den for å se nye meldinger.
- Appen bruker omtrent 170 MB minne (RAM) på en boks med fire kjerner, som en Raspberry Pi. Målt på PC.
