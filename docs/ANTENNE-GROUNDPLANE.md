# Groundplane-antenne voor P2000 (169,650 MHz) bouwen en afregelen met een NanoVNA-H4

Een kwartgolf-groundplane is de eenvoudigste goede buitenantenne voor de T-Echo-ontvanger: één verticale
straler en vier schuine radialen, gebouwd op een chassisconnector. Deze handleiding gaat stap voor stap van
materiaal tot afgeregelde antenne. Het afregelen gebeurt met een NanoVNA-H4 met de
[DipStick](https://github.com/HamRadioDude/NanoVNA-DipStick)-firmware (versie DT-1.17).

P2000 zendt op **169,650 MHz** (FLEX), verticaal gepolariseerd.

> **Verwachting.** De T-Echo ontvangt alleen. Een goed afgestemde antenne helpt, maar **hoogte en vrij zicht
> helpen meer** dan de laatste millimeters afregelen. Een groundplane buiten op 6 m hoogte verslaat een perfect
> afgeregelde antenne binnen. Afregelen tot SWR < 1,5 is ruim voldoende.

## 1. De maten

| | Berekening | Maat |
|---|---|---|
| Golflengte λ | 299,79 / 169,65 | 176,7 cm |
| Kwartgolf λ/4 | 176,7 / 4 | 44,2 cm |
| **Straler, eindmaat** (verwacht) | λ/4 × 0,95 à 0,97 (verkortingsfactor door draaddikte en eindeffect) | **ca. 42 – 43 cm** |
| **Straler, op lengte knippen** | bewust te lang, zie hieronder | **45,5 cm** |
| **Radialen** (4 stuks) | ca. 5 % langer dan λ/4, niet kritisch | **46 cm** |
| Hoek radialen | 30 – 45° naar beneden | geeft ca. 50 Ω |

**Waarom 45,5 cm?** Een te lange antenne resoneert te laag. Met 45,5 cm ligt de resonantie rond de 156 – 160 MHz.
Dat valt precies binnen de band **Marine (156 – 162 MHz)** die DipStick standaard kent, zodat je de dip op het
scherm ziet. Daarna knip je in één keer naar de juiste lengte. Knippen kan altijd; verlengen niet.

**Meetpunt.** De lengte van de straler meet je vanaf de bovenkant van de connectorflens (waar de radialen vastzitten)
tot de punt. De radialen meet je vanaf het montagegat tot de punt.

**Gevoeligheid.** Bij deze lengte schuift de resonantie ongeveer **0,4 MHz per millimeter**. Een centimeter te
lang is dus ongeveer 4 MHz te laag.

## 2. Materiaal

- **Chassisconnector** SO-239 met vierkante flens (4 gaten). N-female met flens kan ook en is waterdichter.
- **Straler en radialen:** massief koperdraad 2,5 mm² (installatiedraad, isolatie eraf), of messing/RVS-staaf van
  2 – 3 mm. Ongeveer 2,3 m in totaal.
- 4 boutjes M3 met moeren, ringen en kabelschoentjes (voor de radialen).
- **Coax** naar de T-Echo. Kort (< 5 m): RG-58 is prima. Langer: H-155 of Aircell 7, want RG-58 verliest op 170 MHz
  ruwweg 1,5 – 2 dB per 10 m.
- **Verloopstukken:**
  - PL-259 (of N) naar SMA, voor de NanoVNA. De poorten van de H4 zijn SMA-female.
  - Naar de antenne-aansluiting van jouw T-Echo. Controleer welke connector daarop zit.
- Zelfvulkaniserende tape of krimpkous met lijm, om de connector buiten waterdicht te maken.
- Een stuk PVC-buis of een mastbeugel om de antenne op te zetten.
- Gereedschap: soldeerbout (60 W of meer, de middenpin neemt veel warmte op), kniptang, vijl, rolmaat of schuifmaat.

## 3. Bouwen

```
                 |   straler 45,5 cm (later ca. 42,5)
                 |   gesoldeerd in de middenpin
                 |
           ______|______   SO-239-flens
          /     [O]     \
         /       |       \     4 radialen van 46 cm,
        /        |        \    30–45° naar beneden,
       /         |         \   vast op de 4 flensgaten
                 |
               coax naar T-Echo / NanoVNA
```

1. **Knip** de straler op 45,5 cm en de vier radialen op 46 cm. Vijl de uiteinden glad.
2. **Straler:** vertin het einde en soldeer het in de middenpin van de SO-239. Houd hem kaarsrecht en verticaal.
3. **Radialen:** buig aan één kant een oogje of pers er een kabelschoentje op. Zet ze met M3-boutjes vast in de vier
   flensgaten. Zorg voor goed contact: schuur de flens blank of gebruik een tandveerring.
4. **Buig** de radialen 30 – 45° naar beneden, alle vier gelijk en kruiselings verdeeld (90° uit elkaar).
5. Zet de antenne voor het meten al **op de plek waar hij komt**, of in elk geval vrij in de lucht, minstens 1 m van
   metaal, muren en jezelf. Je hand of een tafel in de buurt verstemt de antenne merkbaar.

## 4. De NanoVNA-H4 voorbereiden

1. Laad de accu op en zet hem aan.
2. **Settings → Generator chip: Si5351** (deze H4 heeft een Si5351; een update kan dit terugzetten).
3. Sluit aan **PORT 1** (rechtsboven als de poorten naar boven wijzen) het verloopstuk SMA → PL-259 en een **korte**
   coax-jumper aan. Daarmee meet je straks aan de antenne. Een kort stukje is belangrijk: een lange kabel maakt de
   SWR mooier dan hij is, door de kabelverliezen.

### 4.1 Kalibreren (OPEN, SHORT, LOAD)

Kalibreer altijd op het punt waar je de antenne aansluit, dus **aan het eind van die jumper of dat verloopstuk**, en
niet op de kale poort.

1. **Main menu → Calibrate → VHF/UHF (45 – 475 MHz).** Dat bereik dekt zowel de band Marine als 169,65 MHz.
2. Volg de pijl op het scherm. Draai de onderdelen uit de doos één voor één op het eind van je jumper:
   - **OPEN** (open dopje),
   - **SHORT** (kortsluitdopje),
   - **LOAD** (50 Ω-belasting).
   Zit er een verloopstuk tussen (het kalibratiesetje is SMA), draai dan het setje op een SMA-female/PL-259-stuk
   aan het eind, of kalibreer aan de SMA-kant en zet het korte verloopstuk er pas daarna op. Op 170 MHz maakt
   één klein verloopstuk weinig uit.
3. DipStick waarschuwt als je het verkeerde onderdeel aansluit ("That reads like an OPEN").
4. Na afloop staat bij de band niet meer **STARTER** of **IMPORTED**, maar jouw eigen kalibratie.

**Controle:** sluit de LOAD nog eens aan en open **Tune Mode** op 169,650 MHz (zie stap 6). De SWR moet ongeveer
1,0 zijn en de impedantie ongeveer 50 Ω. Zo niet, kalibreer opnieuw.

Doe de kalibratie opnieuw als je een andere kabel of een ander verloopstuk gebruikt.

## 5. Grof afregelen: de dip zoeken in de band Marine

1. Sluit de antenne aan op de jumper.
2. **Antenna Check → BAND → Other services → Marine.** DipStick meet nu van 156 tot 162 MHz.
3. Lees af:
   - **BEST SWR … at … MHz**: de laagste SWR en bij welke frequentie. Die frequentie is de **resonantie
     f<sub>gemeten</sub>**.
   - Staat de dip **tegen de linkerrand** (DipStick meldt dat de dip buiten de sweep ligt), dan is de antenne nog
     te lang voor dit venster. Knip 1 cm van de straler en meet opnieuw.
   - Staat de dip **tegen de rechterrand** of zie je geen dip, ga dan meteen naar stap 6 (Tune Mode).
4. **Negeer de hint SHORTEN/LENGTHEN** op dit scherm. Die rekent naar het midden van de band Marine (159 MHz),
   niet naar P2000.
5. **Bereken de nieuwe lengte:**

   ```
   nieuwe lengte = huidige lengte × f_gemeten / 169,65
   ```

   **Voorbeeld:** de straler is 45,5 cm en de dip ligt op 158,4 MHz.
   45,5 × 158,4 / 169,65 = **42,5 cm**.
6. Knip de straler eerst op **3 mm langer** dan de berekende lengte, in het voorbeeld 42,8 cm. Meet opnieuw.
   Vanaf hier valt de dip buiten het venster van Marine; ga verder met stap 6.

Tip: **SAVE** bewaart de meting, en **COMPARE** legt een latere meting eroverheen. Zo zie je de dip schuiven.

## 6. Fijn afregelen op 169,650 MHz: Tune Mode

1. **Main menu → Tune Mode → FREQ**, typ **169.650** en druk op **MHz**.
2. Je ziet live:
   - de **SWR** (groot), met een witte streep voor de beste waarde sinds je dit scherm opende;
   - de **impedantie R + jX**;
   - **SERIES L** of **SERIES C**.
3. Lees uit wat je moet doen:

   | Op 169,650 MHz | Betekenis | Actie |
   |---|---|---|
   | **SERIES L** (X positief, inductief) | resonantie ligt lager: antenne te lang | 1 – 2 mm afknippen |
   | **SERIES C** (X negatief, capacitief) | resonantie ligt hoger: antenne te kort | radialen iets omhoog buigen, of een nieuwe straler |
   | X ≈ 0, SWR < 1,5 | klaar | |

4. **De dip zelf vinden:** draai aan de jog om de frequentie te verschuiven. Druk op de jog om de stapgrootte te
   wisselen, bijvoorbeeld 100 kHz. Waar de SWR het laagst is, ligt de resonantie. Ligt die onder 169,65 MHz, knip
   dan bij: ongeveer **1 mm per 0,4 MHz**.
5. **Knip in kleine stappen** (1 – 2 mm) en meet na elke knip. Houd je handen weg van de antenne tijdens het meten.
6. **De R bijstellen met de radialen** (als X ≈ 0 maar de SWR nog boven 1,3 ligt):
   - R lager dan 50 Ω (bijvoorbeeld 35 – 40): buig de radialen **verder naar beneden**.
   - R hoger dan 50 Ω: buig ze **iets omhoog** (vlakker).
   Na het buigen verschuift de resonantie een beetje; controleer X opnieuw.

**Doel:** SWR **< 1,5** op 169,650 MHz. Onder 1,2 is uitstekend. Bij alleen ontvangen merk je het verschil tussen
1,2 en 1,5 niet.

## 7. Controle met de volledige kabel

1. Kalibreer **niet** opnieuw. Meet nu via de **echte coax** die naar de T-Echo gaat, in Tune Mode op 169,650 MHz.
2. Is de SWR via de lange kabel opvallend **beter** dan direct aan de antenne? Dan zijn dat kabelverliezen. Dat is
   normaal, maar het is een reden om een betere kabel te nemen als het verschil groot is.
3. Optioneel: in **Cable Check** meet je de lengte en het verlies van de kabel. Doe dat met de kabel open aan het
   andere eind, zonder antenne. Cable Check gebruikt de HF-kalibratie (en VHF/UHF voor korte kabels).

## 8. Plaatsen en weerbestendig maken

1. Zo **hoog en vrij** mogelijk, verticaal, minstens 1 – 2 m van andere antennes en metalen dakgoten.
2. Wikkel de connector met **zelfvulkaniserende tape**, met daaroverheen een laag UV-bestendige isolatietape. Laat
   onderaan een druppellus in de coax zakken.
3. Meet na het plaatsen nog één keer in Tune Mode. Op de mast kan de resonantie een paar honderd kHz verschuiven.
   Dat is meestal geen reden om opnieuw te knippen.

## 9. Resultaat controleren met de T-Echo

De decoder logt bij elke FLEX-sync een RSSI en het aantal foute woorden:

```
# sync #140 pol - rssi -104.5: frame 12.055 fixed 17 bits, 3 bad words, 0 pages
```

- Noteer **voor** het wisselen van antenne een tijdje de RSSI en de `bad words`. Dat kan via
  `sensor.p2000_core_rssi` in Home Assistant, of via de voetregel van het LCD.
- Doe hetzelfde **na** het wisselen.
- **Beter** is: een hogere RSSI (minder negatief, bijvoorbeeld van −104 naar −95 dBm), minder `bad words` en minder
  gemiste of verminkte meldingen.

## Problemen

| Wat je ziet | Oorzaak | Oplossing |
|---|---|---|
| **NO CAL** of grijs getal | geen kalibratie voor dit bereik | stap 4.1 (VHF/UHF) |
| SWR overal hoog, geen dip | slecht contact middenpin of radialen, kabel stuk | solderingen en boutjes nakijken; kabel testen met Cable Check |
| Dip springt als je beweegt | jijzelf of een kabel loopt langs de antenne | afstand houden, coax haaks van de antenne weg laten lopen |
| SWR goed aan de antenne, slecht via de kabel | kabel of connector slecht, of een mantelstroom | andere kabel; eventueel een paar ferrietkernen op de coax vlak onder de antenne |
| De resonantie wil niet hoger | straler te lang gelaten | verder knippen (0,4 MHz per mm) |
| Te ver geknipt | | radialen iets omhoog geeft een klein beetje terug; anders een nieuwe straler (draad kost weinig) |

## Op de pc (optioneel)

Wil je een grafiek over een breder bereik, bijvoorbeeld 150 – 190 MHz, met een Smith-kaart en export naar
Touchstone (.s1p)? Sluit de NanoVNA aan op USB en gebruik **NanoVNA-Saver**. Dat werkt ook met DipStick. Op NixOS:
`nix shell nixpkgs#nanovna-saver -c NanoVNASaver`. Je moet daarvoor lid zijn van de groep `dialout`.
