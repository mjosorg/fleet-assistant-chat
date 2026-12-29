# Changelog

## 0.3.0
- Et nytt hus trenger bare å koble seg til ett av husene i en kanal. Det huset går god for det nye hos de andre
- Hus som er med på den måten, står under **Andre hus** med hvem som gikk god for dem, og kan kobles fra. De ser
  bare kanalene dere har sammen
- Et hus dere har koblet fra selv, slipper ikke inn igjen uten en ny kode
- Alle husene i kanalen må ha 0.3.0 før et nytt hus kan bli med på denne måten. Integrasjonen er uendret
- Fjernet en ufarlig feilmelding om 127.0.0.1 i loggen

## 0.2.0
- Offentlige kanaler gjelder nå på tvers: alle i huset, og i husene dere er koblet til, kan finne dem og bli med
  uten invitasjon. Begge husene må ha 0.2.0
- Offentlige kanaler er nå kryptert. Den som blir med, ser det som skrives etterpå
- Offentlige kanaler fra før virker som før, men bare i huset. Lag en ny for å ha med andre hus
- Integrasjonen er uendret

## 0.1.1
- Bruker mindre minne: rundt 170 MB i stedet for 200 på en boks med fire kjerner

## 0.1.0
Første utgave.
- Offentlige kanaler for alle i huset, og private, krypterte kanaler, også med andre hus
- Koble til andre hus med en engangskode
- Egen Matrix-server (Tuwunel 2.1.1) i appen
