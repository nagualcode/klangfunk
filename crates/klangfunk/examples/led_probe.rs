//! Finds which MIDI message lights a LED: lights each note in turn and prints it.
//! Watch the controller and note the number printed when the LED you look for is lit.
//!
//!   cargo run --release -p klangfunk --example led_probe -- "DJControl Compact" [channel 1-16] [from] [to]
//!
//! Notes already known to drive other LEDs on the Compact (0x01-0x56 on channel 1) are
//! easy to skip with `from`/`to`. Everything is turned off again at the end.

use std::{thread::sleep, time::Duration};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = args.first().cloned().unwrap_or_default();
    let ch: u8 = args.get(1).and_then(|s| s.parse::<u8>().ok()).unwrap_or(1).clamp(1, 16) - 1;
    let from: u8 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
    let to: u8 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(127).min(127);
    let out = midir::MidiOutput::new("led_probe").expect("midi");
    let ports = out.ports();
    let Some(port) = ports.iter().find(|p| out.port_name(p).is_ok_and(|n| n.contains(&name))) else {
        eprintln!("no output port containing {name:?}. Ports:");
        for p in &ports {
            eprintln!("  {}", out.port_name(p).unwrap_or_default());
        }
        return;
    };
    let mut conn = out.connect(port, "probe").expect("connect");
    println!("channel {} notes {from}..={to}; one every 400 ms", ch + 1);
    for n in from..=to {
        println!("note {n} (0x{n:02X})");
        let _ = conn.send(&[0x90 | ch, n, 127]);
        sleep(Duration::from_millis(400));
        let _ = conn.send(&[0x90 | ch, n, 0]);
    }
}
