//! Explicit opt-in, bounded local diagnostic recording. Never store the raw POST.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::Write,
    sync::atomic::{AtomicU64, Ordering},
    sync::{Mutex, OnceLock},
    time::Instant,
};

#[cfg(test)]
thread_local! {
    pub(crate) static FRAME_TIME: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

#[derive(Default)]
struct Aliases(HashMap<String, String>);

impl Aliases {
    fn id(&mut self, raw: &str) -> String {
        if raw.is_empty() || raw == "0" {
            return raw.to_owned();
        }
        let n = self.0.len() + 1;
        self.0
            .entry(raw.into())
            .or_insert_with(|| format!("700000000{:08}", n))
            .clone()
    }

    fn player(&mut self, p: &mut Value) {
        let Some(obj) = p.as_object_mut() else { return };
        obj.retain(|k, _| {
            matches!(
                k.as_str(),
                "steamid"
                    | "spectarget"
                    | "team"
                    | "activity"
                    | "observer_slot"
                    | "state"
                    | "match_stats"
                    | "weapons"
            )
        });
        for key in ["steamid", "spectarget"] {
            if let Some(Value::String(s)) = obj.get_mut(key) {
                *s = self.id(s);
            }
        }
        obj.insert("name".into(), json!("POV"));
    }

    fn frame(&mut self, data: &gsi_cs2::Body, game: crate::state::GsiGameVersion) -> Option<Value> {
        let mut v = serde_json::to_value(data).ok()?;
        let root = v.as_object_mut()?;
        root.retain(|k, _| {
            matches!(
                k.as_str(),
                "provider" | "map" | "round" | "player" | "allplayers" | "bomb"
            )
        });
        if let Some(p) = root.get_mut("player") {
            self.player(p);
        }
        if let Some(Value::Object(players)) = root.get_mut("allplayers") {
            for (id, mut p) in std::mem::take(players) {
                self.player(&mut p);
                let key = self.id(&id);
                p["name"] = json!(format!("P{key}"));
                players.insert(key, p);
            }
        }
        for path in ["/provider/steamid", "/bomb/player"] {
            if let Some(Value::String(s)) = v.pointer_mut(path) {
                *s = self.id(s);
            }
        }
        if let Some(Value::Object(b)) = v.get_mut("bomb") {
            b.insert("position".into(), json!("0 0 0"));
        }
        if let Some(Value::Object(provider)) = v.get_mut("provider") {
            provider.insert("timestamp".into(), json!(0));
            provider.insert(
                "name".into(),
                json!(if game == crate::state::GsiGameVersion::Cs2 {
                    "Counter-Strike 2"
                } else {
                    "Counter-Strike: Global Offensive"
                }),
            );
        }
        if let Some(Value::Object(map)) = v.get_mut("map") {
            for team in ["team_ct", "team_t"] {
                if let Some(Value::Object(t)) = map.get_mut(team) {
                    t.remove("name");
                    t.remove("flag");
                    t.remove("logo");
                }
            }
            let hostage = map
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|s| s.starts_with("cs_"));
            map.insert(
                "name".into(),
                json!(if hostage { "cs_offline" } else { "de_offline" }),
            );
        }
        Some(v)
    }
}

struct Recording {
    file: File,
    aliases: Aliases,
    start: Instant,
    dir: std::path::PathBuf,
    epoch: u64,
    segment_ms: u64,
    parts: u8,
    bytes: usize,
}

const PART_LIMIT: usize = 32 * 1024 * 1024;
const MAX_PARTS: u8 = 8;

impl Recording {
    fn append(&mut self, mut record: Value, elapsed: u64) -> std::io::Result<()> {
        let ms = elapsed.saturating_sub(self.segment_ms);
        record["ms"] = json!(ms);
        let mut bytes = serde_json::to_vec(&record)?;
        if bytes.len() >= PART_LIMIT {
            return Err(std::io::Error::other("oversize GSI record"));
        }
        if self.bytes + bytes.len() + 1 > PART_LIMIT {
            if self.parts >= MAX_PARTS || ms == 0 {
                return Err(std::io::Error::other("recording segment limit reached"));
            }
            let next = self.epoch + elapsed;
            self.file = File::create_new(self.dir.join(format!("replay-{}-{next}.jsonl", std::process::id())))?;
            // A segment starts at zero, but the PID, aliases and original
            // session clock are shared by every part of the recording.
            self.segment_ms = elapsed;
            self.parts += 1;
            self.bytes = 0;
            record["ms"] = json!(0);
            bytes = serde_json::to_vec(&record)?;
        }
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.bytes += bytes.len();
        Ok(())
    }
}

#[derive(Default)]
struct Controller {
    checked: Option<Instant>,
    ticket: Option<u64>,
    recording: Option<Recording>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

static AUDIO_TICKET: AtomicU64 = AtomicU64::new(0);

fn audio_record(stage: &'static str, kind: &str, count: u16, now: u64) -> Option<Value> {
    if !matches!(
        kind,
        "kill"
            | "kill_confirmation"
            | "assist"
            | "player_death"
            | "round_win"
            | "round_loss"
            | "bomb_plant"
            | "bomb_defuse"
            | "hostage_rescue"
            | "hostage_interact"
            | "hostage_pickup"
    ) {
        return None;
    }
    Some(json!({"unix_ms":now,"stage":stage,"kind":kind,"count":count}))
}

// Never block playback on disk I/O or add audio stages to a replay journal.
pub(crate) fn audio(stage: &'static str, kind: &str, count: u16) {
    use std::sync::mpsc::{SyncSender, sync_channel};
    static QUEUE: OnceLock<Option<SyncSender<(u64, Value)>>> = OnceLock::new();
    let ticket = AUDIO_TICKET.load(Ordering::Relaxed);
    if ticket == 0 || cfg!(test) {
        return;
    }
    let now = now_ms();
    if now.checked_sub(ticket).is_none_or(|age| age >= 1_800_000) {
        return;
    }
    let Some(row) = audio_record(stage, kind, count, now) else {
        return;
    };
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = sync_channel::<(u64, Value)>(256);
        std::thread::Builder::new()
            .name("kc-audio-trace".into())
            .spawn(move || {
                let dir = crate::infrastructure::logging::local_state_dir().join("Diagnostics");
                let mut remaining = 0usize;
                let mut current = 0;
                for (session, entry) in rx {
                    if session != AUDIO_TICKET.load(Ordering::Relaxed) {
                        continue;
                    }
                    let path = dir.join(format!("audio-{}-{session}.jsonl", std::process::id()));
                    if session != current {
                        current = session;
                        remaining = (2 * 1024 * 1024usize)
                            .saturating_sub(path.metadata().map_or(0, |m| m.len() as usize));
                    }
                    let line = format!("{entry}\n");
                    if line.len() > remaining {
                        continue;
                    }
                    remaining -= line.len();
                    if let Ok(mut f) = File::options().create(true).append(true).open(path) {
                        let _ = f.write_all(line.as_bytes());
                    }
                }
            })
            .ok()?;
        Some(tx)
    });
    if let Some(tx) = queue {
        let _ = tx.try_send((ticket, row));
    }
}

impl Controller {
    fn refresh(&mut self, dir: &std::path::Path, now: u64, developer: bool) {
        let ticket = match std::fs::read_to_string(dir.join("record-gsi.txt")) {
            Ok(text) => text.trim().parse::<u64>().ok().filter(|start| {
                *start > 0 && now.checked_sub(*start).is_some_and(|age| age < 1_800_000)
            }),
            Err(e) if developer && e.kind() == std::io::ErrorKind::NotFound => Some(0),
            Err(_) => None,
        };
        if ticket == self.ticket {
            return;
        }
        self.ticket = ticket;
        self.recording = None;
        if ticket.is_none() {
            return;
        }
        let path = dir.join(format!("replay-{}-{now}.jsonl", std::process::id()));
        match std::fs::create_dir_all(dir).and_then(|_| File::create_new(path)) {
            Ok(file) => {
                self.recording = Some(Recording {
                    file,
                    aliases: Aliases::default(),
                    start: Instant::now(),
                    dir: dir.to_owned(),
                    epoch: now,
                    segment_ms: 0,
                    parts: 1,
                    bytes: 0,
                })
            }
            Err(err) => {
                crate::infrastructure::logging::service_log(&format!("GSI recording failed: {err}"))
            }
        }
    }
}

fn write_record(make: impl FnOnce(&mut Aliases) -> Option<Value>) {
    if cfg!(test) {
        return;
    }
    static CONTROL: OnceLock<Mutex<Controller>> = OnceLock::new();
    let Ok(mut state) = CONTROL.get_or_init(Default::default).lock() else {
        return;
    };
    if state.checked.is_none_or(|t| t.elapsed().as_millis() >= 500) {
        state.checked = Some(Instant::now());
        let dir = crate::infrastructure::logging::local_state_dir().join("Diagnostics");
        state.refresh(
            &dir,
            now_ms(),
            std::env::var("KC_RECORD_GSI").as_deref() == Ok("1"),
        );
        AUDIO_TICKET.store(state.ticket.unwrap_or(0), Ordering::Relaxed);
    }
    let Some(r) = state.recording.as_mut() else {
        return;
    };
    let elapsed = r.start.elapsed().as_millis() as u64;
    if elapsed >= 1_800_000 {
        return;
    }
    let Some(record) = make(&mut r.aliases) else {
        return;
    };
    if let Err(err) = r.append(record, elapsed) {
        state.recording = None;
        crate::infrastructure::logging::service_log(&format!("GSI recording stopped: {err}"));
    }
}

pub fn input(data: &gsi_cs2::Body, game: crate::state::GsiGameVersion) {
    write_record(|aliases| Some(json!({"gsi":aliases.frame(data,game)?,"game":game})));
}

// Only accepted Legacy evidence for the current POV. Never persist the
// SourceMod line, player names, Steam IDs, victim or server path.
pub(crate) fn bridge(kind: &str, count: u16, weapon: &str, hs: bool, last: bool, wallshot: bool) {
    write_record(|_| {
        if weapon.len() > 64
            || !weapon
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return None;
        }
        Some(
            json!({"bridge":kind,"count":count,"weapon":weapon,"headshot":hs,"last":last,"wallshot":wallshot}),
        )
    });
}

pub fn output(e: &crate::state::KillEvent) {
    if e.steamid == "test" {
        return;
    }
    write_record(|_| Some(summary(e)));
}

pub(crate) fn summary(e: &crate::state::KillEvent) -> Value {
    let mut summary = json!({"event":e.event_kind,"count":e.kill_count,
        "grenade":e.is_grenade_kill,"knife":e.is_knife_kill,"reward":e.money_reward,
        "last":e.is_last_kill,"assist":e.is_assist,"headshot":e.is_headshot});
    if e.is_wallshot {
        summary["wallshot"] = json!(true);
    }
    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_trace_only_accepts_anonymous_game_events() {
        assert_eq!(
            audio_record("queued_mixer", "kill", 5, 17),
            Some(json!({"unix_ms":17,"stage":"queued_mixer","kind":"kill","count":5}))
        );
        assert!(audio_record("requested", "PrivateName", 1, 17).is_none());
    }
    #[test]
    fn split_preserves_clock_aliases_and_prevents_overwrite() {
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("kc-split-{pid}-{}", now_ms()));
        std::fs::create_dir(&dir).unwrap();
        let flag = dir.join("record-gsi.txt");
        std::fs::write(&flag, "100").unwrap();
        let mut c = Controller::default();
        c.refresh(&dir, 100, false);
        let r = c.recording.as_mut().unwrap();
        let alias = r.aliases.id("player");
        r.bytes = PART_LIMIT - 1;
        r.append(json!({"label":"a"}), 240).unwrap();
        r.append(json!({"label":"b"}), 257).unwrap();
        assert_eq!(r.aliases.id("player"), alias);
        let second = dir.join(format!("replay-{pid}-340.jsonl"));
        let text = std::fs::read_to_string(&second).unwrap();
        let offsets: Vec<_> = text.lines().map(|s| serde_json::from_str::<Value>(s).unwrap()["ms"].clone()).collect();
        assert_eq!(offsets, [json!(0), json!(17)]);
        r.bytes = PART_LIMIT;
        r.parts = MAX_PARTS;
        assert!(r.append(json!({}), 300).is_err());
        drop(c);
        std::fs::remove_file(second).unwrap();
        std::fs::remove_file(dir.join(format!("replay-{pid}-100.jsonl"))).unwrap();
        std::fs::remove_file(flag).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn live_control_defaults_off_rotates_and_expires() {
        let dir =
            std::env::temp_dir().join(format!("kc-capture-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir(&dir).unwrap();
        let flag = dir.join("record-gsi.txt");
        let mut c = Controller::default();
        c.refresh(&dir, 100, false);
        assert!(c.recording.is_none());
        for start in [100, 200] {
            std::fs::write(&flag, start.to_string()).unwrap();
            c.refresh(&dir, start, false);
            assert!(c.recording.is_some());
            c.refresh(&dir, start + 1, false);
            assert_eq!(c.ticket, Some(start));
        }
        c.refresh(&dir, 1_800_200, false);
        assert!(c.recording.is_none());
        std::fs::write(&flag, "0").unwrap();
        c.refresh(&dir, 201, true);
        assert!(c.recording.is_none());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::remove_file(flag).unwrap();
        for start in [100, 200] {
            std::fs::remove_file(dir.join(format!("replay-{}-{start}.jsonl", std::process::id())))
                .unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn recorded_frame_roundtrips_without_identity_or_auth() {
        let mut v = crate::gsi::gsi_sanitizer_tests::sample_payload();
        v["map"]["round"] = json!(1);
        v["map"]["team_ct"]["score"] = json!(1);
        v["map"]["round_wins"] = json!({});
        v["player"]["state"]["armor"] = json!(100);
        v["player"]["name"] = json!("PrivateName");
        v["player"]["clan"] = json!("PrivateClan");
        v["auth"] = json!({"token":"PrivateToken"});
        v["provider"] = json!({"name":"Counter-Strike 2","appid":730,"version":14202,
            "timestamp":111,"steamid":"76561198000000000"});
        v["bomb"] =
            json!({"position":"123 321 456","state":"planting","player":"76561198000000000"});
        let body = serde_json::from_value(v).unwrap();
        let mut clean = Aliases::default()
            .frame(&body, crate::state::GsiGameVersion::Cs2)
            .unwrap();
        assert_eq!(clean["player"]["steamid"], clean["provider"]["steamid"]);
        assert!(!clean.to_string().contains("Private"));
        assert!(!clean.to_string().contains("76561198000000000"));
        assert!(clean.get("auth").is_none());
        assert_eq!(clean["bomb"]["position"], "0 0 0");
        assert_eq!(clean["bomb"]["player"], clean["provider"]["steamid"]);
        clean["auth"] = json!({"token":"offline"});
        serde_json::from_value::<gsi_cs2::Body>(clean).unwrap();
    }
}
