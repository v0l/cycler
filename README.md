<img src="assets/icon.svg" width="64" alt="">

# cycler

Battery cycle testing driven by the cells rather than by pack voltage. It
charges, rests, discharges and counts amp-hours, and every decision it makes
(taper, float, cut off) is made on the highest or lowest cell, because a pack
with one weak cell is only as good as that cell.

Part of the [bench suite](https://github.com/v0l/bench-suite), a launcher that installs, updates
and starts it alongside the other bench tools.

Built for a Pylontech US2000C on the bench with an OWON bench supply and a
programmable load, but the devices sit behind traits: a pack is anything that
reports cells, a charger is anything that can be set and switched, and a load
is anything that can sink current, including a resistor bank you switch by
hand. A battery with no BMS at all works too, on voltage limits alone.

![cycler](docs/screenshot.png)

## What it does

- **Charge** through the standard stages: pre-charge a flat pack, bulk at
  constant current, absorb at constant voltage, then terminate when the
  current falls to C/20 and stays there. Lead-acid goes on to a float and
  recharges when it sags; lithium stops, because sitting at a float voltage
  only ages it. Three modes: `standard` (the full sequence), `top-balance`
  (hold at the top for hours afterwards so passive balancers can work), and
  `bulk-only` (constant current, stop at the ceiling, no absorption).
- **Terminate on current, not on a gauge.** A pack with no BMS has no state of
  charge to read, and plenty of BMSs never report 100%. The tail current at
  the absorb voltage is what says full, and it is only believed while the
  supply is actually holding that voltage.
- **Discharge** in CC, CV, CR or CP, stopping on the first cell to reach its
  floor rather than waiting for the BMS to trip.
- **Stop at a state of charge** in either direction, for putting a pack into
  storage at 50% rather than leaving it full or flat.
- **Run cycle plans**: charge, rest, discharge counting amp-hours, rest,
  repeated, giving measured capacity against the pack's nameplate rating.
- **Describe the pack once**: chemistry, series and parallel, and every
  voltage and current limit follows. Series is taken from the BMS when there is
  one, guessed from resting voltage when there is not.
- **Charge a battery with no BMS** (lead-acid, a bare pack) on pack-voltage
  limits, read by whichever instrument can see the terminals. SOC starts as an
  estimate from the chemistry's open-circuit curve, and once a capacity test
  has measured the pack it is counted from current instead, placed at full by
  a charge and at empty by a discharge.
- **Show the BMS's own alarms**, so a protection state is visible rather than
  inferred from the numbers.
- **Log** every sample to CSV: pack, current, SOC, SOH, cycles, temperature,
  per-cell millivolts, balancing flags, alarms, charger setpoint, load totals.
- **Watch** it live in a GUI, or run it from the CLI.

## Hardware support

| Role | Backend | Notes |
|---|---|---|
| Pack, serial | `pylontech-console`, `pylontech-rs485`, `seplos`, `pace`, `daly`, `jk`, `jbd` | Any [battery-control](https://github.com/v0l/battery-control) backend that reports cells. Baud and RS485 address default per protocol; override with `BMS_BAUD` and `BMS_ADDRESS`. |
| Pack, Bluetooth | `jk-ble`, `jbd-ble`, `sok`, `renogy` | Found by scanning; the target is the BLE address. Scan length is `BLE_SCAN_SECS`, default 6. |
| Pack, none | `none` | No BMS: lead-acid, or a bare pack on a plain charger. Voltage and current come from whichever instrument can see the terminals, every limit becomes a pack-voltage limit, and SOC is interpolated from the chemistry's OCV curve until a capacity test measures the pack, after which it is counted from current. The GUI forgets a measured capacity on request, and remembers it across restarts until then. |
| Charger | `owon` | OWON SPE/SP/SPS series over SCPI, including CC/CV regulation readback. |
| Load | `oel` | OWON OEL15/30/60 series over SCPI, including the instrument's own battery test mode. |
| Load | `dl24` | Atorch DL24 over USB HID. Mind the voltage rating: the family shares one USB id across very different models. |
| Load | `passive` | Anything dumb: a resistor bank, bulbs, an inverter. Current comes from the pack's shunt through the BMS. |

Devices are enumerated at runtime, never hardcoded:

```
cycler devices
```

### Linux

The Atorch DL24 load and any USB serial adapter need no group or root: [`packaging/linux/60-cycler.rules`](packaging/linux/60-cycler.rules) tags them `uaccess`, so the logged in user gets the device. The `.deb` and the AUR package install it to `/usr/lib/udev/rules.d/` and the `.tar.gz` carries it; for the archive copy it there and run `sudo udevadm control --reload && sudo udevadm trigger`. Bluetooth needs no rule.

## Usage

```bash
# What is plugged in, and what each backend could open
cycler devices

# Work out the limits for a pack you know nothing about
cycler profile --chemistry li-ion --series 13 --parallel 4 --cell-ah 3.5

# Charge to full and stop, logging every sample
cycler charge --mode auto --max-current 3 --log run.csv

# Top balance: hold at the top for up to 48 h so the balancers can work
cycler charge --mode top-balance --target-mv 3450 --hold-hours 48

# Discharge at 3 A until the first cell reaches 3.0 V
cycler discharge --setpoint 3 --floor-mv 3000

# Constant power instead, on a load that supports it
cycler discharge --mode cp --setpoint 150

# Storage: charge to 50% and stop, or run a full pack down to 50%
cycler charge --mode standard --stop-at-soc 50
cycler discharge --setpoint 3 --stop-at-soc 50

# Lead-acid, no BMS: absorb at 14.4 V, float at 13.6, terminate under 2 A
cycler charge --pack none: --chemistry lead-acid --series 6 --cv 14.4 \
  --max-current 10 --stop-current 2

# Capacity test: charge, rest, discharge counting Ah, rest. Twice.
cycler cycle --cycles 2 --max-current 3 --discharge-a 3 --log test.csv

# GUI
CYCLER_LOG=run.csv cycler-ui

# What happened: every step, why it ended and on which cell
cycler log -f
```

Both programs write a rotating log in the data directory (`cycler log --path`,
on Linux `~/.local/share/cycler`). Set the level with `CYCLER_LOG_LEVEL`, or
`cycler log --level debug` to change it on a run already going.

Specs are `kind:target`, and the target may be omitted to take the first
device found: `--pack pylontech-console:/dev/ttyUSB2`, `--load oel:`, or
`--load 'passive:2x 55W bulb'`.

Other commands: `probe` (identify one device), `scpi` (identify an instrument
or fire a command; `--discover` tries a battery of likely queries), `load`
(drive a load by hand), `sniff` and `reset` (DL24 counters).

The GUI picks devices from the same registry, remembers what you chose in
`~/.config/cycler/devices.json`, and shows battery, charger and load as
separate cards with a cell table and a history chart.

## Disclaimer

**Provided as is, without warranty of any kind.** See LICENSE.

This software commands a power supply and an electronic load connected to a
battery. Batteries store a lot of energy and fail badly: lithium cells can
vent, catch fire or explode, lead-acid cells give off hydrogen and spill acid,
and any pack can deliver enough current through a wrong connection to start a
fire. Software cannot make that safe.

Everything here depends on instruments and a BMS reporting the truth over
cables that can fall out, and on limits that you set. A wrong series count, a
wrong chemistry, a load on the wrong battery or a protocol quirk in a device
this code has never met can all end with a pack being overcharged or
over-discharged. Several of the backends have never run against hardware at
all (see Status).

You are responsible for your own wiring, fusing, limits and supervision. Do
not leave a test unattended, and do not rely on this program as the only thing
between a battery and a fault.

## Safety

The design assumes the program itself will fail, and tries to fail closed. It
is not a substitute for being in the room.

- Cell ceiling, cell floor, pack temperature and a hard limit above the ceiling
  all stop the output. With no BMS, the same limits are applied to pack
  voltage, so set them for your chemistry: the defaults are 15S lithium.
- A cell over the ceiling pulls the whole charge setpoint down by its
  overshoot rather than stopping, which is how a pack stays inside a cell
  limit without ending the charge. A cell over the *hard* limit cuts the
  output, and a pack that does that repeatedly ends the run.
- Absorption has a clock as well as a current: a pack that never terminates
  stops on `absorb_max` rather than charging all night.
- The BMS's own alarms stop the run. It is the only instrument wired to every
  cell and it has already decided something is wrong, so anything it flags
  that is not on the ignore list ends the charge or discharge. The default
  list holds one entry, `balanc`, because packs that report balancing as an
  alarm would otherwise never finish an absorption.
- The supply's hardware limits are armed before a run starts, at the absorb
  voltage plus its margin and a quarter above the charge current. That is the
  one protection that survives this program crashing, and it never widens a
  limit already set on the panel.
- A pack below its chemistry's cold limit is not charged: 0 C for LiFePO4 and
  Li-ion, because a lithium cell below freezing plates metal on its anode
  instead of charging and will take the current while it does it. LTO and
  lead-acid go colder, and every chemistry may be discharged colder than it
  may be charged.
- Two consecutive failed BMS reads stop the output: no telemetry, no charging.
- The BMS, the supply and the load all measure the same terminals, so they are
  cross-checked every poll. An instrument that is switched on and sees no
  voltage is disconnected; one that reads a tenth away from the battery (or
  two volts, whichever is larger) is on a different battery. Three polls in a
  row of either stops the run, because every limit after that is being applied
  to the wrong pack. Cable drop at a few amps sits inside the tolerance.
- If the output is on and the pack still reports no current after 90 seconds,
  the run stops. A tripped breaker, a BMS refusing charge, a load over its
  voltage rating and a lead in the wrong place all look the same from here,
  and none of them should sit there pretending to work. Float and balance
  holds are exempt, because a full pack legitimately takes nothing.
- The load measures its own terminals, and a reading that disagrees with the
  pack by more than 10% (or 2 V) means the leads are on something else. The
  card turns red and a discharge refuses to start.
- The charger's output state is read back from the supply, not assumed. If the
  supply says it is on while the controller wants it off, the card turns red.
  A supply found delivering with no plan running is switched off.
- Ctrl-C (and SIGTERM, SIGHUP) stops the hardware before exit, in both the CLI
  and the GUI. `Drop` alone is not enough: a signal terminates the process
  without running it, leaving a supply delivering into the pack.
- Where supported, arm the instrument's own cutoff as well (`VOLT:LIM` on the
  supply, battery-test `VSTop` on the OEL load). Hardware limits survive a
  crashed program.

An uncontrolled (`passive`) load cannot be switched off by cycler. It measures
and warns, and the BMS is your only backstop. Do not leave one running.

## Status

Verified against hardware: the Pylontech console backend, the OWON SPE6103
supply, and the Atorch DL24 (read, command and recovery paths).

Written from documentation but not yet run against the device: the OWON OEL
load backend. Written and compiled but untested: the other BMS backends, where
the risk is in the default baud and address rather than the protocol, since
those come from battery-control. Bluetooth discovery runs and returns cleanly
with nothing paired; no BLE pack has been connected.

## Development

```
cargo test          # state machines and protocol decoders, no hardware needed
cargo run -p cycler-cli -- devices
cargo run -p cycler-ui
```

Layout:

- `crates/core`: devices, charge and discharge controllers, cycle planner,
  discovery, CSV. The controllers are pure state machines with the clock
  injected, so the charge and discharge logic is testable without a battery.
- `crates/cli`: batch runs and protocol tools.
- `crates/ui`: egui front end; a worker thread owns the hardware so the UI
  never blocks on a serial port, and the chart is drawn directly rather than
  through a plotting crate.

Environment overrides: `CYCLER_LOG` (GUI CSV path), `CYCLER_LOG_LEVEL`,
`CYCLER_DATA_DIR`, `BLE_SCAN_SECS`,
`BMS_BAUD`, `BMS_ADDRESS`, `OWON_LOAD_BAUD`, and
`DL24_MAX_V` / `DL24_MAX_A` / `DL24_MAX_W`, since the DL24 reports its ratings
in an undocumented field and the mapping is inferred from one device.

## Protocol notes

Two of these instruments were reverse-engineered rather than documented, and
the details are in the source where the code needs them:

- The Pylontech C series rejects the `~20...` frame protocol on its console
  port and only answers the interactive CLI, so the backend drives that.
- The Atorch DL24's USB HID protocol is not the `FF 55` serial protocol every
  other project documents. It never pushes, must be polled, and stays silent
  until it receives a HID SET_IDLE followed by an init sweep. A setpoint sent
  before a mode is selected is accepted and ignored, and a bad command
  sequence wedges the firmware until the USB port is reset.

## Licence

GPL-3.0-or-later. Copyright © 2026 Kieran Harkin. You may share and change it under the terms of
the GNU General Public License, version 3 or any later version; see [LICENSE](LICENSE). Releases
before the next release were published under MIT and stay available under it.
