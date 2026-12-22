//! Manual check of output switching on real hardware, silent (volume 0).
//!
//! Lists the outputs, plays a generated tone and moves it across every device, checking
//! that the position keeps running. `cargo run -p player --example output_switch`

use player::player::{NowPlayingMeta, Player};
use std::time::Duration;

fn tone(secs: u32) -> Vec<u8> {
    let (rate, frames) = (44_100u32, 44_100 * secs);
    let data = frames * 4;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 4).to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for i in 0..frames {
        let s = ((i as f32 * 0.05).sin() * 8000.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn start(player: &mut Player) {
    let (source, hint) =
        player::decoder::from_stream_with_len(std::io::Cursor::new(tone(60)), None);
    let meta = NowPlayingMeta {
        title: "tone".into(),
        artist: String::new(),
        album: String::new(),
        duration: Duration::from_secs(60),
        artwork: None,
        replay_gain: Default::default(),
        album_context: false,
    };
    player.play(source, meta, hint).expect("play");
    player.set_volume(0.0);
}

fn main() {
    let devices = player::output::list_devices().expect("list");
    for d in &devices {
        println!(
            "{} {:?} {} [{}]",
            if d.is_default { "*" } else { " " },
            d.kind,
            d.name,
            d.id
        );
    }
    let mut player = Player::new();
    start(&mut player);
    let mut targets: Vec<Option<String>> = devices.iter().map(|d| Some(d.id.clone())).collect();
    targets.push(Some("wasapi:gone".into()));
    targets.push(None);
    let mut failed = 0;
    for target in targets {
        let before = player.get_position();
        let result = player.set_output_device(target.clone());
        std::thread::sleep(Duration::from_millis(700));
        let moved = player.get_position().saturating_sub(before);
        let ok = result.is_ok()
            && moved >= Duration::from_millis(400)
            && moved < Duration::from_millis(1500);
        failed += usize::from(!ok);
        println!(
            "{} {target:?}: {result:?}, +{} ms",
            if ok { "ok  " } else { "FAIL" },
            moved.as_millis()
        );
    }
    // A new track takes over the device's own format again.
    start(&mut player);
    std::thread::sleep(Duration::from_millis(500));
    println!("next track at {} ms", player.get_position().as_millis());
    std::process::exit(if failed == 0 { 0 } else { 1 });
}
