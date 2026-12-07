# Labstash writing conventions

How values, names and attributes are written. The server **enforces** the value rules
on writes (422 with a suggested fix) and **accepts loose input in searches**, which it
converts to this form before matching. Everything else here is house style that the
MCP tool descriptions teach Claude.

Sources: SI Brochure (BIPM, 9th ed.), NIST SP 811 and SP 330, IEC 60062 (marking codes),
ISO 261/965 (metric threads), KiCad library conventions.

## 1. Values with units (enforced)

Write a value as **number, space, prefix+unit**: `10 kΩ`, `100 nF`, `3.3 V`, `16 MHz`.

| Rule | Right | Wrong | Source |
|---|---|---|---|
| One space between number and unit | `10 kΩ`, `25 °C`, `1 %` | `10kΩ`, `25°C`, `1%` | SI / NIST SP 811 §7.2 (only angle °, ′, ″ go without a space) |
| Prefix attached to the unit, no space | `kΩ`, `µF` | `k Ω` | SI |
| Prefix case matters | `k` kilo, `M` mega, `m` milli | `K` (that's kelvin) | SI |
| Micro is `µ` | `4.7 µF` | `4.7 uF`, `4.7 mfd` | SI |
| Ohm is `Ω` | `220 Ω` | `220 ohm`, `220R` | SI |
| Decimal point, leading zero, no trailing zeros | `0.5 %`, `4.7 kΩ` | `.5 %`, `4.70 kΩ`, `4,7 kΩ` | NIST SP 811 §10.5 |
| Engineering notation: number from 1 to under 1000, prefixes in steps of 1000 | `100 nF`, `250 mW`, `500 g` | `0.1 µF`, `0.25 W`, `0.5 kg` | house rule (see note) |
| Lengths never go below mm, as on mechanical drawings | `0.4 mm`, `250 mm`, `1.5 m` | `400 µm`, `1500 mm` | house rule |
| Units are never pluralised or abbreviated further | `5 m` | `5 ms` (that's milliseconds), `5 mtrs` | SI |
| Percent and tolerance | `±1 %`, `±5 %` | `1%`, `+/-1%` | SI / NIST |
| Litre is capital `L` | `250 mL` | `250 ml` | SI allows `l` or `L`; `L` can't be misread as `1` |

**Note on engineering notation.** SI only recommends picking a prefix that gives a
readable number. Labstash requires exactly one way to write each value, so `100 nF`
and `0.1 µF` can't both exist and a search for either finds the same thing.

Units the server checks:

| Quantity | Unit | Examples |
|---|---|---|
| Resistance | Ω | `4.7 kΩ`, `1 MΩ`, `470 mΩ` |
| Capacitance | F | `22 pF`, `100 nF`, `470 µF` |
| Inductance | H | `10 µH`, `2.2 mH` |
| Voltage | V | `3.3 V`, `50 V`, `400 mV` |
| Current | A | `20 mA`, `2 A` |
| Power | W | `250 mW`, `5 W` |
| Frequency | Hz | `32.768 kHz`, `16 MHz` |
| Charge (batteries) | Ah | `2.5 Ah` (not `2500 mAh`) |
| Energy | Wh | `10 Wh` |
| Time | s | `10 ms`, `5 s` |
| Length | m | `0.4 mm`, `1.75 mm`, `5 m` (mm is the smallest) |
| Mass | g | `500 g`, `1 kg` |
| Volume | L | `250 mL`, `1 L` |
| Temperature | °C | `25 °C`, `-40 °C` (no prefixes) |
| Ratio | % | `±1 %`, `20 %` (no prefixes) |

Values that are plain numbers or start with a letter (`0805`, `M3`, `PLA`, `TO-220`)
are not checked: they aren't measurements.

**Common mistakes the server catches and suggests a fix for:** `4k7` → `4.7 kΩ`,
`10K` → `10 kΩ`, `100n` → `100 nF`, `0.1uF` → `100 nF`, `220R` → `220 Ω`,
`10kohm` → `10 kΩ`, `2500mAh` → `2.5 Ah`, `1%` → `1 %`.

Lookalike characters are fixed silently, since they look identical on screen:
Greek `μ` (U+03BC) becomes micro sign `µ` (U+00B5), and the ohm sign `Ω` (U+2126) becomes
Greek capital omega `Ω` (U+03A9).

## 2. Search (loose input)

Searches accept what you'd type on a phone. `10k`, `10K`, `4k7`, `0.1u`, `100n`,
`10kohm` and `1%` are converted to the form above before matching. A value without a
unit matches any unit: `10k` finds `10 kΩ` and `10 kHz`.

The `4k7` style is IEC 60062's marking code, made for printing on tiny parts and on
schematics, where a decimal point can vanish. It's fine to type, but stored values use
SI form.

## 3. Items

One item per distinct thing you'd reach for: `Resistor 10 kΩ 0805` and
`Resistor 10 kΩ THT` are two items.

- **Name:** `<Kind> <main value> <package or size>`. For example `Resistor 10 kΩ 0805`,
  `Capacitor 100 nF 50 V 0805`, `Screw M3 × 10 ISO 4762`, `PLA black 1 kg`.
- **Category:** lowercase, singular, one word where possible: `resistor`, `capacitor`,
  `inductor`, `diode`, `led`, `transistor`, `ic`, `connector`, `switch`, `crystal`,
  `module`, `screw`, `nut`, `washer`, `insert`, `wire`, `filament`, `glue`, `tape`,
  `tool`.
- **Attributes:** lowercase keys, values per section 1. Use these keys:

| Category | Keys |
|---|---|
| resistor | `resistance`, `tolerance`, `power`, `package` |
| capacitor | `capacitance`, `voltage`, `dielectric` (`C0G`, `X7R`, `electrolytic`), `package` |
| inductor | `inductance`, `current`, `package` |
| led | `colour`, `package`, `forward_voltage` |
| ic, transistor, diode | `part_number`, `package` |
| crystal | `frequency`, `package` |
| screw | `thread`, `length`, `head`, `material` |
| nut, washer, insert | `thread`, `material` |
| wire | `cross_section` or `gauge`, `colour`, `length` |
| filament | `material`, `colour`, `diameter`, `weight` |

## 4. Packages

- **SMD passives: use the imperial (EIA) code**, as KiCad and most suppliers do:
  `0402`, `0603`, `0805`, `1206`. Metric codes reuse the same digits for different
  sizes: metric `0603` is imperial `0201`. Never use metric codes here.
- **Other packages: the JEDEC/KiCad name with a hyphen**: `SOT-23`, `SOIC-8`, `DIP-8`,
  `TO-220`, `QFN-32`.
- **Through-hole passives:** `THT`.

## 5. Fasteners

ISO 261 metric threads: `M` + nominal diameter in mm. Length after a multiplication
sign `×` (U+00D7), in mm without the unit: `M3 × 10`. Coarse pitch is implied. Write
fine pitch only when it isn't coarse: `M8 × 1 × 20`.

Name the head by standard: `ISO 4762` (socket head cap, formerly DIN 912), `ISO 7380`
(button head), `ISO 10642` (countersunk), `ISO 4032` (hex nut).

## 6. Filament

- `material` as the maker writes it, in capitals: `PLA`, `PETG`, `ABS`, `ASA`, `TPU 95A`.
  Variants follow: `PLA Matte`, `PLA Silk`.
- `colour`: plain lowercase English: `black`, `white`, `jade white`.
- `diameter`: `1.75 mm`. `weight`: `1 kg`, `500 g`, `250 g` (net filament, not spool).
- Counted in rolls (`pcs`). Name: `PLA black 1 kg`.

## 7. Other

- **Wire:** `cross_section` in mm² (`0.34 mm²`), or `gauge` as `AWG 22`. Pick one per
  item; don't convert.
- **Dates:** ISO 8601 in UTC: `2026-12-07T14:03:00.000Z`.
- **Location codes:** `P1`, `P1-001`. Projects and loans use readable codes:
  `LED-MATRIX`, `LOAN-ANNA`.
- **Measures** (the `item.measure` column) are identifiers, not display units:
  `pcs`, `mm`, `g`, `ml`.
