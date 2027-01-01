#[test]
fn thrown_kills_never_route_to_a_knife_only_slot() {
    use crate::soundpack::manifest::{PackManifest, SlotFiles};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../SourceAssets/GameStyles");
    let mut styles = 0;
    let mut packs = 0;
    for style in std::fs::read_dir(root).unwrap().flatten() {
        let dir = style.path().join("soundpacks");
        if !dir.is_dir() { continue; }
        let before = packs;
        for pack in std::fs::read_dir(dir).unwrap().flatten() {
            let folder = pack.path();
            if !folder.join("manifest.json").is_file() { continue; }
            let mut manifest = PackManifest::load_from_dir(&folder).unwrap();
            // A sentinel distinguishes a routing error from intentionally shared files.
            manifest.audio.as_mut().unwrap().slots.insert("knife".into(),
                SlotFiles::Single("__knife_only__.wav".into()));
            let mut ctx = battlefield6_context();
            ctx.preset_name = pack.file_name().to_string_lossy().into_owned();
            ctx.master_name = ctx.preset_name.clone();
            ctx.base_dir = folder.to_string_lossy().into_owned();
            ctx.is_grenade_kill = true;
            ctx.knife_priority = true;
            for count in [1, 2, 5, 8] {
                ctx.kill_count = count;
                ctx.is_first_kill = count == 1;
                ctx.is_last_kill = count == 5;
                for priority in [true, false] {
                    ctx.grenade_priority = priority;
                    let entries = manifest.resolve_audio(&ctx, &ctx.base_dir);
                    assert!(!entries.iter().any(|e| e.path.ends_with("__knife_only__.wav")),
                        "{} count={count}", ctx.preset_name);
                }
            }
            packs += 1;
        }
        if packs > before { styles += 1; }
    }
    assert!(styles >= 23);
    println!("Verified {styles} styles, {packs} sound packs");
}

#[test]
fn extended_styles_decode_normal_and_special_kills() {
    use std::{fs::File, io::BufReader};
    use crate::soundpack::manifest::PackManifest;
    for style in ["battlefield6","calabiyau","sanguosha","cod2022","rdr2","warthunder","leagueoflegends","titanfall2"] {
        let folder = source_sound_pack(style, style);
        let manifest = PackManifest::load_from_dir(&folder).unwrap();
        let mut ctx = battlefield6_context();
        ctx.base_dir = folder.to_string_lossy().into_owned();
        ctx.preset_name = style.to_string();
        ctx.master_name = style.to_string();
        for count in 1..=6 {
            for kind in ["kill","headshot","knife","grenade"] {
                ctx.kill_count = count;
                ctx.is_headshot = kind == "headshot";
                ctx.is_knife_kill = kind == "knife";
                ctx.is_grenade_kill = kind == "grenade";
                ctx.is_last_kill = count == 5;
                let entries = manifest.resolve_audio(&ctx, &ctx.base_dir);
                assert!(!entries.is_empty(), "{style} {count} {kind}");
                for entry in entries {
                    let file = File::open(&entry.path).unwrap_or_else(|_| panic!("{}",entry.path));
                    let mut decoder = rodio::Decoder::new(BufReader::new(file)).unwrap();
                    assert!(decoder.any(|sample| sample.abs() > 0.001), "silent {}",entry.path);
                }
            }
        }
    }
}

#[test]
fn offline_sound_matrix() {
    use crate::soundpack::manifest::PackManifest;
    use crate::state::EventChannel;
    use std::collections::BTreeSet;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../SourceAssets/GameStyles");
    let mut seen = BTreeSet::new();
    let mut styles = 0;
    for style in std::fs::read_dir(root).unwrap() {
        let style = style.unwrap();
        let dir = style.path().join("soundpacks");
        if !dir.is_dir() {continue;}
        let mut packs = 0;
        let mut routes = 0;
        let mut resolved = 0;
        for pack in std::fs::read_dir(dir).unwrap() {
            let folder = pack.unwrap().path();
            if !folder.join("manifest.json").is_file() { continue; }
            let manifest = PackManifest::load_from_dir(&folder).unwrap();
            packs += 1;
            let mut ctx = battlefield6_context();
            ctx.preset_name = folder.file_name().unwrap().to_string_lossy().into_owned();
            ctx.master_name = ctx.preset_name.clone();
            ctx.base_dir = folder.to_string_lossy().into_owned();
            for kind in ["kill","headshot","knife","grenade","assist","last","bomb_plant","bomb_defuse","round_win","round_loss","player_death"] {
                let economy = kind.starts_with("round") || kind.starts_with("bomb");
                for count in 1..=if kind=="kill" {10} else {1} {
                    ctx.is_knife_kill = kind=="knife";
                    ctx.is_grenade_kill = kind=="grenade";
                    ctx.is_headshot = kind=="headshot";
                    ctx.is_assist = kind=="assist";
                    ctx.is_last_kill = kind=="last";
                    ctx.is_first_kill = kind=="kill" && count==1;
                    ctx.kill_count = if economy || ctx.is_assist || kind=="player_death" {0} else if ctx.is_last_kill {5} else {count};
                    ctx.event_channel = if economy {EventChannel::Economy} else {EventChannel::Combat};
                    ctx.event_kind = Some(if economy || ctx.is_assist || kind=="player_death" {kind} else {"kill"}.into());
                    ctx.play_main_audio = ctx.kill_count>0;
                    let files = manifest.resolve_audio(&ctx,&ctx.base_dir);
                    routes += 1;
                    resolved += usize::from(!files.is_empty());
                    for f in files {
                        if !seen.insert(f.path.clone()) {continue;}
                        let file = std::fs::File::open(&f.path).unwrap_or_else(|_| panic!("missing {}",f.path));
                        let mut decoder = rodio::Decoder::new(std::io::BufReader::new(file)).unwrap();
                        assert!(decoder.any(|s| s.abs()>0.001),"silent {}",f.path);
                    }
                }
            }
        }
        assert!(packs>0);
        styles+=1;
        println!("KC_STYLE {} {packs} {routes} {resolved}",style.file_name().to_string_lossy());
    }
    assert_eq!(styles,23);
    println!("KC_METRIC audio_files={}",seen.len());
}
