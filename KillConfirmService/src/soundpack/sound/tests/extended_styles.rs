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
