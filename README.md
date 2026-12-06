# Upisivač

Upisuje `.img` i `.iso` slike na USB fleš. Radi na **macOS-u** i **Windowsu**, kao jedan mali program bez instalacije.
Napisan u Rustu.

**Preuzimanje:** [vahidzekic.github.io/upisivac](https://vahidzekic.github.io/upisivac/) ili [Releases](https://github.com/vahidzekic/upisivac/releases/latest).

![Upisivač](docs/screenshot.jpg)

## Šta ume

- Slike `.img`, `.iso`, `.raw`, `.bin` i iste spakovane kao `.xz`, `.gz` ili `.zip` (raspakuje ih u toku upisa).
- Nudi samo USB fleševe i SD kartice. Unutrašnji diskovi i disk sa sistemom se nikad ne nude, a diskovi veći od 256 GB tek kad to izričito uključiš.
- Posle upisa **proverava** upisano (čita ga nazad i poredi), pa izbacuje fleš.
- Opciono **dodaje fajl na fleš** posle upisa, na prvu FAT particiju (npr. `rig.txt` za Rudar OS ili podešavanja za Raspberry Pi).
- Upozori ako ISO nije „hibridna“ slika (npr. Windows instalacione ISO slike ne rade ovim načinom).
- Srpski i engleski.

## Pokretanje

| Sistem | |
|---|---|
| macOS 11+ | Raspakuj `Upisivac-macOS.zip` i otvori `Upisivač.app`. Prvi put: desni klik → **Otvori** (program nije potpisan Apple sertifikatom). Pri upisu macOS traži tvoju lozinku. |
| Windows 10/11 | Pokreni `Upisivac-Windows.exe` i dozvoli administratorska prava. SmartScreen: **Više informacija → Ipak pokreni**. |

## Komandna linija

```
upisivac lista
upisivac upisi <slika> <disk> [--fajl rig.txt] [--bez-provere] [--veliki] [--da]
upisivac --en list | write …            (engleski)
```

Na macOS-u `upisi` traži lozinku u macOS prozoru (može i sa `sudo`). Program sa jednom putanjom (`upisivac slika.img`) otvara prozor sa tom slikom.

## Kako radi

- **macOS:** spisak diskova iz `diskutil`; program radi kao običan korisnik, a `/dev/rdiskN` otvara Apple-ov `authopen` (macOS prozor za lozinku) i predaje ga programu. Zato slika može da bude bilo gde, i u Desktop/Downloads.
- **Windows:** spisak iz `Get-Disk` (samo USB/SD); particije fleša se zaključaju i odmontiraju, pa se piše na `\\.\PhysicalDriveN`.
- Prvi blok slike (tabela particija) upisuje se poslednji, da sistem ne bi montirao nove particije dok upis traje.

## Prevođenje

```
cargo test
bash scripts/build-mac.sh      # dist/Upisivač.app i dist/Upisivac-macOS.zip (Apple Silicon + Intel)
cargo build --release          # na Windowsu: target\release\upisivac.exe
```

GitHub Actions na svaki push prevodi i testira obe verzije, uključujući pravi upis na virtuelni disk (macOS disk image i Windows VHD), a na tag `v*` pravi izdanje.

---

## English

**Upisivač** ("writer") writes `.img` and `.iso` images – also compressed `.xz`, `.gz`, `.zip` – to USB drives on macOS and Windows. Only USB/SD drives are offered (never internal or system disks; disks over 256 GB only when you allow it), the data is verified after writing, and you can optionally copy an extra file to the first FAT partition. Download from the [releases page](https://github.com/vahidzekic/upisivac/releases/latest). Command line: `upisivac --en list`, `upisivac --en write <image> <disk> [--file F] [--no-verify] [--allow-large] [--yes]`.

Licenca / License: MIT
