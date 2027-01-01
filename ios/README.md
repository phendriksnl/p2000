# P2000 voor iOS – proef met Blood Native Plasma

Afzonderlijke mobiele client voor de bestaande P2000-server. Start met vijf verzonnen
meldingen. **Ophalen** vraagt maximaal 40 berichten op via `/api/meldingen?limit=40&test=false`.
**Ververs** werkt de lijst handmatig bij. **Demo** herstelt de voorbeelden.
De tijd uit de API staat in UTC. De webpreview kan externe verzoeken blokkeren.
Gebruik uitsluitend demogegevens voor schermafbeeldingen en tests.

| Meldingen | Brandweer | Detail |
|---|---|---|
| ![Lijst](p2000-frame.png) | ![Filter](p2000-fire.png) | ![Detail](p2000-detail.png) |

De beelden komen uit de Plasma-webpreview op 393 × 852 CSS-pixels, met Blood Browser.
De tests controleren navigatie, filtering, JSON met extra velden en foutafhandeling.
De netwerkverbinding op iOS is nog niet getest. Kaart, push en live updates ontbreken.

## Bouwen vanuit de hoofdmap van deze repo

Gebruik [Blood Native](https://github.com/erkamyaman/blood-native) op revisie
`111be652588dd88ce5490ed52b1d5584ecd6fdd2` met Blood 0.0.30. Voer `npm ci` uit in
de Blood Native-checkout en zet de map `standalone` daarvan op het zoekpad.
Voor de preview zijn Node 22.18+ en Clang met wasm-ld nodig.

```sh
plasma test ios
plasma preview ios 4896
```

Open de lokale preview op `http://localhost:4896`. Voor de Apple-simulator op
een Mac met Apple Silicon en Xcode:

```sh
plasma doctor ios
plasma build ios-sim ios
plasma run ios ios
```
