# EDID fixtures

Real EDIDs used by `tests/edid_fixtures.rs`.

| File | Device | Interesting because |
| --- | --- | --- |
| `lg-oled-c9-hdmi.bin` | LG OLED C9 | DD+ with JOC (Atmos), MAT with object audio, DTS-HD without DTS:X |
| `lg-oled55b6v-hdmi-denon-avr-x2300w-hdmi.bin` | Denon AVR-X2300W | DTS:X bit set, Atmos, 8-channel PCM |
| `vizio-m60c3-hdmi-onkyo-txnr555.bin` | Onkyo TX-NR555 | DTS:X, Atmos, TrueHD |
| `samsung-q800t-hdmi2.1.bin` | Samsung Q800T | DD+ and MAT without object audio bits |
| `sony-x900f-hdmi.bin` | Sony X900F | DTS core, no DTS-HD |
| `dell-p2415q-hdmi2.0.bin` | Dell P2415Q | Monitor, PCM stereo only |

Source: the edid-decode test data (v4l-utils), MIT licensed — see
`LICENSE-edid-decode`.
