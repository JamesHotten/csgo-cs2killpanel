//! Exercise the actual Axum router, including extractors and response serialization.
//! No socket, companion process, real game directories or audio device is opened.
use super::*;
use crate::infrastructure::auth::CONTROL_AUTH_HEADER;
use axum::{
    body::{Body, to_bytes},
    extract::Request,
    http::header::{CACHE_CONTROL, CONTENT_TYPE},
    response::Response,
};

const TOKEN: &str = "offline-router";

struct Client {
    state: Arc<AppState>,
    router: Router,
}

impl Client {
    fn new() -> Self {
        let mut state = isolated();
        Arc::get_mut(&mut state).unwrap().control_token = TOKEN.into();
        let router = service_router(state.clone());
        Self { state, router }
    }

    async fn request(
        &self,
        uri: &str,
        body: Option<Value>,
        authorized: bool,
        status: StatusCode,
    ) -> Value {
        // Axum's ServiceExt exposes Service without a separate tower dependency.
        async fn dispatch(
            mut router: impl axum::ServiceExt<
                Request,
                Response = Response,
                Error = std::convert::Infallible,
            >,
            req: Request,
        ) -> Response {
            router.call(req).await.unwrap()
        }
        let mut req = Request::builder().uri(uri);
        if authorized {
            req = req.header(CONTROL_AUTH_HEADER, TOKEN);
        }
        let req = if let Some(value) = body {
            req.method("POST")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(value.to_string()))
                .unwrap()
        } else {
            req.body(Body::empty()).unwrap()
        };
        let response = dispatch(self.router.clone(), req).await;
        assert_eq!(response.status(), status, "{uri}");
        if uri.starts_with("/events") && status.is_success() {
            assert_eq!(response.headers()[CACHE_CONTROL], "no-store");
        }
        let bytes = to_bytes(response.into_body(), 512 * 1024).await.unwrap();
        if !status.is_success() || bytes.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn get(&self, uri: &str) -> Value {
        self.request(uri, None, true, StatusCode::OK).await
    }

    async fn post(&self, uri: &str, body: Value) -> Value {
        self.request(uri, Some(body), true, StatusCode::OK).await
    }

    async fn settings(&self, uri: &str, body: Value, expected: Value) {
        let accepted = self.post(uri, body).await;
        assert_eq!(self.get(uri).await, accepted, "{uri}: GET after POST");
        for (name, value) in expected.as_object().unwrap() {
            assert_eq!(&accepted[name], value, "{uri}: {name}");
        }
    }
}

#[tokio::test]
async fn gsi_and_control_routes_are_distinct_and_preserve_baselines() {
    let c = Client::new();
    c.request("/health", None, false, StatusCode::UNAUTHORIZED)
        .await;
    c.request("/test/1", Some(json!({})), false, StatusCode::UNAUTHORIZED)
        .await;
    assert_eq!(c.get("/health").await["ok"], true);
    assert_eq!(c.get("/port").await["port"], c.state.args.port);
    let mut bad = frame(false);
    bad["auth"] = json!({});
    c.request("/", Some(bad), true, StatusCode::UNAUTHORIZED)
        .await;
    for (i, version) in ["cs2", "csgo_legacy", "cs2"].iter().enumerate() {
        let set = json!({"version":version});
        c.settings("/gsi-game/settings", set.clone(), set.clone())
            .await;
        let mut v = frame(i == 1);
        for kills in [0, 1, 1] {
            v["player"]["state"]["round_kills"] = json!(kills);
            v["player"]["state"]["money"] = json!(2000 + kills * 1500);
            c.request("/", Some(v.clone()), false, StatusCode::OK).await;
            c.post("/gsi-game/settings", set.clone()).await;
        }
        let batch = c.get(&format!("/events?after={i}&wait_ms=250")).await;
        assert_eq!(batch["events"].as_array().unwrap().len(), 1);
        assert_eq!(batch["events"][0]["is_knife_kill"], true);
        assert_eq!(batch["events"][0]["money_reward"], 1500);
        assert_eq!(batch["cursor"], i + 1);
    }
    let status = c.get("/gsi-status").await;
    assert_eq!(status["posts"], 9);
    assert_eq!(status["parse_errors"], 1);
}

#[tokio::test]
async fn style_audio_and_objective_settings_roundtrip() {
    let c = Client::new();
    let cf = json!({"active":true, "streak_mode":"loop:5", "first_kill_special_audio":true,
        "last_kill_special_audio":false, "assist_audio_enabled":true, "headshot_special_audio_priority":true,
        "knife_special_audio_priority":false, "grenade_special_audio_priority":true});
    c.settings("/crossfire/settings", cf.clone(), cf).await;
    c.settings("/streak/settings", json!({"active":true,"streak_mode":"custom:2.50",
        "assist_audio_setting_active":true,"assist_audio_enabled":false,"sanguosha_priorities":[true,false,true]}),
        json!({"active":true,"streak_mode":"custom:2.5","assist_audio_enabled":false})).await;
    assert_eq!(c.get("/crossfire/settings").await["active"], false);
    assert_eq!(
        c.state
            .sanguosha_priorities
            .each_ref()
            .map(|a| a.load(Ordering::Relaxed)),
        [true, false, true]
    );
    for (uri, patch) in [
        ("/money/mode", json!({"mode":"rules"})),
        ("/money/mode", json!({"mode":"delta"})),
        (
            "/csol/settings",
            json!({"voice_picks":{"kill_1":"Excellent.wav"},"special_voice_priority":true,"last_kill_special_audio":false}),
        ),
        (
            "/doubao/settings",
            json!({"audio_paths":{"knife":"刀杀.wav"}}),
        ),
        (
            "/dagoujiao/settings",
            json!({"epic_kill_count":7,"headshot_priority":true,"epic_playback_speed":1.25}),
        ),
        ("/audio/interrupt-previous", json!({"enabled":false})),
        ("/spectator/settings", json!({"enabled":true})),
        (
            "/spectator/settings",
            json!({"controlled_bot_enabled":false}),
        ),
    ] {
        c.settings(uri, patch.clone(), patch).await;
    }
    let spectator = c.get("/spectator/settings").await;
    assert_eq!(
        spectator,
        json!({"enabled":false,"spectated_player_enabled":true,
        "replay_enabled":true,"controlled_bot_enabled":false})
    );
    c.settings(
        "/audio/streak-gain",
        json!({"enabled":false,"step_percent":125,"maximum_percent":2}),
        json!({"enabled":false,"step_percent":100,"maximum_percent":100}),
    )
    .await;
    c.settings(
        "/bomb-audio/settings",
        json!({"enabled":true,"volume_percent":130,
        "initial_speed_percent":125,"final_speed_percent":115,"timer_path":"计时.wav"}),
        json!({"enabled":true,"volume_percent":100,"initial_speed_percent":125,
        "final_speed_percent":125,"timer_path":"计时.wav"}),
    )
    .await;
    c.request(
        "/bomb-audio/preview/stop",
        Some(json!({})),
        true,
        StatusCode::NO_CONTENT,
    )
    .await;
    c.post("/audio/volume", json!({"percent":201})).await;
    assert_eq!(c.state.volume_percent.load(Ordering::Relaxed), 200);
}

#[tokio::test]
async fn invalid_requests_do_not_partially_write_or_publish() {
    let c = Client::new();
    let routes = json!({"active":true,"normal":{"mode":"common"},"headshot":{"mode":"default"},
        "knife":{"mode":"custom","custom_path":"  刀杀.wav  "},"assist":{"mode":"common"}});
    c.settings(
        "/event-sound/settings",
        routes.clone(),
        json!({"active":true,
        "knife":{"mode":"custom","custom_path":"刀杀.wav"}}),
    )
    .await;
    let mut broken = routes;
    broken["normal"]["mode"] = json!("default");
    broken["assist"]["mode"] = json!("invalid");
    for (path, value) in [
        ("/event-sound/settings", broken),
        (
            "/streak/settings",
            json!({"active":true,"streak_mode":"custom:0.01"}),
        ),
        ("/money/mode", json!({"mode":"bad"})),
        ("/gsi-game/settings", json!({"version":"unknown"})),
        ("/soundpack", json!({"preset":"not_an_installed_pack"})),
    ] {
        let before = c.get(path).await;
        c.request(path, Some(value), true, StatusCode::BAD_REQUEST)
            .await;
        assert_eq!(c.get(path).await, before, "{path} mutated after rejection");
    }
    c.request("/test/65536", None, true, StatusCode::BAD_REQUEST)
        .await;
    c.request("/test/1?knife=maybe", None, true, StatusCode::BAD_REQUEST)
        .await;
    assert_eq!(c.state.events.latest_cursor(), 0);
}

#[tokio::test]
async fn selected_pack_drives_csol_status_across_actual_pack_changes() {
    let c = Client::new();
    // Exercise the import API with real bundled manifests; "sounds" is staged
    // only at packaging time. This does not alter any source or user files.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../SourceAssets/GameStyles");
    assert_eq!(c.get("/csol/settings").await["active"], false);
    c.post(
        "/streak/settings",
        json!({"active":true,"streak_mode":"loop:10"}),
    )
    .await;
    let mut count = 0;
    let mut styles = 0;
    for dir in std::fs::read_dir(root).unwrap() {
        let dir = dir.unwrap();
        let packs = dir.path().join("soundpacks");
        if !packs.is_dir() {
            continue;
        }
        styles += 1;
        let style = dir.file_name().into_string().unwrap();
        for entry in std::fs::read_dir(packs).unwrap() {
            let folder = entry.unwrap().path();
            if !folder.join("manifest.json").is_file() {
                continue;
            }
            let name = folder.file_name().unwrap().to_str().unwrap();
            let key = format!("custom_{name}");
            let response = c
                .post(
                    "/soundpack",
                    json!({"preset":key,"display_name":name,"custom_path":folder}),
                )
                .await;
            assert_eq!(response["preset"], key);
            assert_eq!(response["display_name"], name);
            assert_eq!(c.get("/soundpack").await, response);
            assert_eq!(
                c.get("/csol/settings").await["active"],
                style == "csol",
                "{key}"
            );
            let preset = c.state.preset.read().await;
            assert_eq!(
                preset.manifest.as_ref().unwrap().game_style.as_deref(),
                Some(style.as_str()),
                "{key}"
            );
            assert_eq!(preset.base_dir, folder.to_string_lossy().replace('\\', "/"));
            count += 1;
        }
    }
    assert_eq!(styles, 23);
    assert!(count >= 64);
    assert_eq!(
        c.state.events.latest_cursor(),
        0,
        "pack switches must not publish a kill"
    );
    println!("KC_METRIC api_imports={count} api_styles={styles}");
}

#[tokio::test]
async fn test_presets_reach_the_widget_queue_once_and_in_order() {
    let c = Client::new();
    let mut expected = Vec::new();
    for (uri, flag) in [
        ("/test/1?first=true&event_kind=kill", "is_first_kill"),
        (
            "/test/2?wallshot=true&headshot=true&event_kind=kill&target_name=%E7%8E%A9%E5%AE%B6",
            "is_wallshot",
        ),
        (
            "/test/3?wallshot=true&grenade=true&event_kind=kill&weapon_name=HE%20Grenade",
            "is_grenade_kill",
        ),
        (
            "/test/4?wallshot=true&knife=true&event_kind=kill",
            "is_knife_kill",
        ),
        (
            "/test/5?last=true&event_kind=kill&animation=last_kill",
            "is_last_kill",
        ),
        (
            "/test/0?assist=true&wallshot=true&event_kind=assist&main=false",
            "is_assist",
        ),
    ] {
        let event = c.post(uri, json!({})).await;
        assert_eq!(event[flag], true);
        assert_eq!(event["is_wallshot"], flag == "is_wallshot");
        assert_eq!(event["event_channel"], "combat");
        expected.push(event);
    }
    assert_eq!(expected[1]["target_name"], "玩家");
    assert_eq!(expected[1]["is_headshot"], true);
    assert_eq!(expected[2]["weapon_name"], "HE Grenade");
    assert_eq!(expected[3]["money_reward"], 1500);
    assert_eq!(expected[4]["kill_count"], 5);
    assert_eq!(expected[4]["animation_key"], "last_kill");
    assert_eq!(expected[5]["money_reward"], 0);
    assert_eq!(expected[5]["play_main_animation"], false);
    for (kind, reward) in [
        ("bomb_plant", 300),
        ("bomb_defuse", 300),
        ("round_win", 3500),
        ("round_loss", 1900),
        ("hostage_interact", 600),
        ("hostage_rescue", 1000),
    ] {
        let uri = format!("/test/0?event_kind={kind}&money_reward={reward}&wallshot=true");
        let event = c.get(&uri).await;
        assert_eq!(event["event_kind"], kind);
        assert_eq!(event["event_channel"], "economy");
        assert_eq!(event["money_reward"], reward);
        assert_eq!(event["is_wallshot"], false);
        expected.push(event);
    }
    let total = expected.len();
    let batch = c.get("/events?after=0&wait_ms=250").await;
    assert_eq!(batch["events"].as_array().unwrap().len(), total);
    assert_eq!(batch["cursor"], total);
    assert_eq!(batch["dropped"], 0);
    for (i, event) in expected.into_iter().enumerate() {
        let mut queued = batch["events"][i].clone();
        let obj = queued.as_object_mut().unwrap();
        assert_eq!(obj.remove("id").unwrap(), i + 1);
        assert!(obj.remove("published_unix_ms").unwrap().as_u64().unwrap() > 0);
        assert_eq!(queued, event);
    }
    let reopen = c.get("/events?skip_backlog=true").await;
    assert_eq!(reopen, json!({"events":[],"cursor":total,"dropped":0}));
    let opened = batch["events"][0]["published_unix_ms"].as_u64().unwrap();
    let recovered = c.get(&format!("/events?skip_backlog=true&opened_ms={opened}")).await;
    assert_eq!(recovered, batch);
    let expired = c.state.events.attach(Some(opened), opened + 10_000).await;
    assert!(expired.events.is_empty());
    assert_eq!(expired.cursor, total as u64);
    c.request(
        &format!("/events?after={total}&wait_ms=250"),
        None,
        true,
        StatusCode::NO_CONTENT,
    )
    .await;
}

#[tokio::test]
async fn service_and_widget_lifecycle_are_scoped_to_registered_clients() {
    let c = Client::new();
    let mut shutdown = c.state.shutdown_tx.subscribe();
    c.request(
        "/client/register",
        Some(json!({"pid":0})),
        true,
        StatusCode::BAD_REQUEST,
    )
    .await;
    for pid in [1, 2, 2] {
        assert_eq!(
            c.post("/client/register", json!({"pid":pid})).await["ok"],
            true
        );
    }
    assert_eq!(c.state.ui_process_ids.read().await.len(), 2);
    c.post("/client/unregister", json!({"pid":2})).await;
    assert!(c.state.ui_process_ids.read().await.contains(&1));
    assert!(shutdown.is_empty());
    assert_eq!(c.post("/shutdown", json!({})).await["ok"], true);
    assert!(shutdown.try_recv().is_ok());
}
