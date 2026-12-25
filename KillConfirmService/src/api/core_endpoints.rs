pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        ok: true,
        service: "kill-confirm-gamebar",
    })
}

pub async fn port(State(app_state): State<Arc<AppState>>) -> Json<PortResponse> {
    Json(PortResponse {
        port: app_state.args.port,
    })
}

fn recent_log(found: bool, last: u64, now: u64) -> bool {
    found && last != 0 && last <= now && now - last <= 120_000
}

pub async fn gsi_status(State(app_state): State<Arc<AppState>>) -> Json<GsiStatusResponse> {
    let now = unix_time_ms();
    let legacy_log_found = app_state.legacy_bridge_connected.load(Ordering::Relaxed);
    let cs2_local_log_found = app_state.cs2_local_bridge_connected.load(Ordering::Relaxed);
    let legacy_ms = app_state.last_legacy_bridge_activity_unix_ms.load(Ordering::Relaxed);
    let cs2_ms = app_state.last_cs2_local_bridge_activity_unix_ms.load(Ordering::Relaxed);
    let last_post = zero_to_none(app_state.last_gsi_post_unix_ms.load(Ordering::Relaxed));
    Json(GsiStatusResponse {
        last_audio_mix: app_state.last_audio_mix.load(Ordering::Relaxed),
        server_unix_ms: now,
        posts: app_state.gsi_posts.load(Ordering::Relaxed),
        parse_errors: app_state.gsi_parse_errors.load(Ordering::Relaxed),
        last_post_unix_ms: last_post,
        last_post_age_ms: last_post.map(|value| now.saturating_sub(value)),
        last_parse_error_unix_ms: zero_to_none(
            app_state
                .last_gsi_parse_error_unix_ms
                .load(Ordering::Relaxed),
        ),
        legacy_log_found,
        legacy_bridge_connected: recent_log(legacy_log_found, legacy_ms, now),
        legacy_bridge_events: app_state.legacy_bridge_events.load(Ordering::Relaxed),
        last_legacy_bridge_activity_unix_ms: zero_to_none(legacy_ms),
        cs2_local_log_found,
        cs2_local_bridge_connected: recent_log(cs2_local_log_found, cs2_ms, now),
        cs2_local_bridge_events: app_state.cs2_local_bridge_events.load(Ordering::Relaxed),
        last_cs2_local_bridge_activity_unix_ms: zero_to_none(cs2_ms),
    })
}

pub async fn cs2_root(State(app_state): State<Arc<AppState>>) -> Json<Cs2RootResponse> {
    let path = detect_cs2_root();
    let cfg_status = path
        .as_ref()
        .map(|value| counter_strike_cfg_status(value, GsiGameVersion::Cs2, app_state.args.port))
        .unwrap_or("not_found");
    Json(Cs2RootResponse {
        found: path.is_some(),
        path: path.map(|value| value.display().to_string()),
        cfg_status,
    })
}

pub async fn counter_strike_root(
    State(app_state): State<Arc<AppState>>,
    Query(query): Query<CounterStrikeRootQuery>,
) -> Result<Json<Cs2RootResponse>, (StatusCode, String)> {
    let version = match query.version.as_deref() {
        Some(value) => GsiGameVersion::from_str(value).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "version must be 'cs2' or 'csgo_legacy'".to_string(),
            )
        })?,
        None => GsiGameVersion::DEFAULT,
    };
    let path = detect_counter_strike_root(version);
    let cfg_status = path
        .as_ref()
        .map(|value| counter_strike_cfg_status(value, version, app_state.args.port))
        .unwrap_or("not_found");
    Ok(Json(Cs2RootResponse {
        found: path.is_some(),
        path: path.map(|value| value.display().to_string()),
        cfg_status,
    }))
}

pub async fn install_counter_strike_cfg(
    State(app_state): State<Arc<AppState>>,
    Query(query): Query<CounterStrikeRootQuery>,
) -> Result<Json<Cs2RootResponse>, (StatusCode, String)> {
    let version = match query.version.as_deref() {
        Some(value) => GsiGameVersion::from_str(value).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "version must be 'cs2' or 'csgo_legacy'".to_string(),
            )
        })?,
        None => GsiGameVersion::DEFAULT,
    };
    let root = detect_counter_strike_root(version).ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            "Counter-Strike installation was not found".to_string(),
        )
    })?;
    let cfg_folder = counter_strike_cfg_folder(&root, version);
    if let Some(previous) = query.previous_port {
        let path = cfg_folder.join(GSI_CONFIG_FILE_NAME);
        if !is_managed_config(&path, previous) {
            return Err((StatusCode::CONFLICT, "Missing or customized CFG; left untouched".into()));
        }
    }
    fs::create_dir_all(&cfg_folder).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "failed to create cfg folder {}: {error}",
                cfg_folder.display()
            ),
        )
    })?;
    let cfg_path = cfg_folder.join(GSI_CONFIG_FILE_NAME);
    let cfg_text = render_gsi_config_text(app_state.args.port);
    fs::write(&cfg_path, cfg_text.as_bytes()).map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to write cfg {}: {error}", cfg_path.display()),
        )
    })?;
    service_log(&format!(
        "installed GSI cfg through service (port {}): {}",
        app_state.args.port,
        cfg_path.display()
    ));

    Ok(Json(Cs2RootResponse {
        found: true,
        path: Some(root.display().to_string()),
        cfg_status: counter_strike_cfg_status(&root, version, app_state.args.port),
    }))
}

fn cfg_uri_port(text: &str) -> Option<u16> {
    text.lines().find_map(|line| {
        line.trim().strip_prefix("\"uri\"")?.trim()
            .strip_prefix("\"http://127.0.0.1:")?.strip_suffix("/\"")?.parse().ok()
    })
}

fn managed_cfg(text: &str, port: u16) -> bool {
    text.trim_start_matches('\u{feff}').replace("\r\n", "\n")
        == render_gsi_config_text(port).replace("\r\n", "\n")
}

fn cfg_entry(root: &std::path::Path, version: GsiGameVersion, port: u16, repair: bool) -> serde_json::Value {
    let folder = counter_strike_cfg_folder(root, version);
    let path = folder.join(GSI_CONFIG_FILE_NAME);
    let mut actual = None;
    let check = || -> std::io::Result<Option<String>> {
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Ok(m) if m.is_file() && m.len() < 65536 => fs::read_to_string(&path).map(Some),
            Ok(_) => Err(std::io::ErrorKind::InvalidData.into()),
            Err(e) => Err(e),
        }
    };
    let mut run = || -> std::io::Result<&'static str> {
        use std::io::Write;
        let previous = check()?;
        if let Some(text) = &previous {
            actual = cfg_uri_port(text);
            if !actual.is_some_and(|p| managed_cfg(text, p)) {
                return Ok("custom");
            }
            if actual == Some(port) {
                return Ok("ready");
            }
        }
        if !repair {
            return Ok(if previous.is_some() { "port_mismatch" } else { "missing" });
        }
        let expected = render_gsi_config_text(port);
        if previous.is_none() {
            fs::File::create_new(&path)?.write_all(expected.as_bytes())?;
        } else {
            let temp = path.with_extension(format!("cfg.{}.tmp", std::process::id()));
            let mut file = fs::File::create_new(&temp)?;
            let result = file.write_all(expected.as_bytes());
            drop(file);
            let result = result.and_then(|_| {
                if check()? != previous {
                    return Err(std::io::ErrorKind::AlreadyExists.into());
                }
                fs::rename(&temp, &path)
            });
            if result.is_err() {
                let _ = fs::remove_file(temp);
            }
            result?;
        }
        if check()?.as_deref() != Some(expected.as_str()) {
            return Ok("error");
        }
        actual = Some(port);
        Ok("updated")
    };
    let status = run().unwrap_or("error");
    serde_json::json!({"version": version, "path": folder, "status": status, "cfg_port": actual})
}

fn cfg_report(port: u16, repair: bool) -> Json<serde_json::Value> {
    let entries: Vec<_> = crate::infrastructure::steam::cfg_installations().into_iter()
        .map(|(root, game)| cfg_entry(&root, game, port, repair)).collect();
    Json(serde_json::json!({"port": port, "entries": entries}))
}

pub async fn inspect_cfgs(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    cfg_report(state.args.port, false)
}

pub async fn repair_cfgs(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    cfg_report(state.args.port, true)
}

fn counter_strike_cfg_folder(root: &std::path::Path, version: GsiGameVersion) -> PathBuf {
    match version {
        GsiGameVersion::Cs2 => root.join("game").join("csgo").join("cfg"),
        GsiGameVersion::CsgoLegacy => root.join("csgo").join("cfg"),
    }
}

fn counter_strike_cfg_status(
    root: &std::path::Path,
    version: GsiGameVersion,
    port: u16,
) -> &'static str {
    let cfg_path = counter_strike_cfg_folder(root, version).join(GSI_CONFIG_FILE_NAME);
    let Ok(actual) = fs::read_to_string(cfg_path) else {
        return "missing";
    };
    if managed_cfg(&actual, port) {
        "ready"
    } else {
        "outdated"
    }
}

#[test]
fn dual_cfg_repair_is_idempotent_and_preserves_custom_files() {
    use crate::infrastructure::steam::cfg_layouts;
    let dir = std::env::temp_dir().join(format!("kc-dual-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let cs2 = dir.join("Counter-Strike Global Offensive");
    let legacy = dir.join("csgo legacy");
    fs::create_dir_all(cs2.join("game/csgo/cfg")).unwrap();
    fs::create_dir_all(legacy.join("csgo/cfg")).unwrap();
    fs::create_dir_all(dir.join("csgo/cfg")).unwrap();
    fs::write(legacy.join("csgo.exe"), []).unwrap();
    let roots = cfg_layouts(vec![cs2.clone(), legacy.clone(), dir.clone(), cs2.clone()]);
    assert_eq!(roots, [(cs2, GsiGameVersion::Cs2), (legacy.clone(), GsiGameVersion::CsgoLegacy)]);
    let path = legacy.join("csgo/cfg").join(GSI_CONFIG_FILE_NAME);
    fs::write(&path, render_gsi_config_text(10087)).unwrap();
    for (root, game) in roots {
        let entry = |port, repair| cfg_entry(&root, game, port, repair);
        let before = entry(18087, false);
        if game == GsiGameVersion::Cs2 {
            assert_eq!(before["status"], "missing");
        } else {
            assert_eq!(before["status"], "port_mismatch");
            assert_eq!(before["cfg_port"], 10087);
        }
        assert_eq!(entry(18087, true)["status"], "updated");
        assert_eq!(entry(18087, true)["status"], "ready");
        assert_eq!(entry(18088, true)["cfg_port"], 18088);
        assert_eq!(counter_strike_cfg_status(&root, game, 18088), "ready");
    }
    let custom = render_gsi_config_text(18088) + "// custom";
    fs::write(&path, &custom).unwrap();
    assert_eq!(cfg_entry(&legacy, GsiGameVersion::CsgoLegacy, 18087, true)["status"], "custom");
    assert_eq!(fs::read_to_string(&path).unwrap(), custom);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn automatic_port_sync_preserves_custom_and_missing_configs() {
    let dir = std::env::temp_dir().join(format!("killconfirm-port-test-{}",std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join(GSI_CONFIG_FILE_NAME);
    assert!(!is_managed_config(&file,10087));
    let original = render_gsi_config_text(10087);
    fs::write(&file,&original).unwrap();
    assert!(is_managed_config(&file,10087));
    assert!(!is_managed_config(&file,18087));
    fs::write(&file,original + "// custom").unwrap();
    assert!(!is_managed_config(&file,10087));
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}

fn is_managed_config(path: &std::path::Path, port: u16) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() < 4096)
        && fs::read_to_string(path).is_ok_and(|text| managed_cfg(&text, port))
}

fn render_gsi_config_text(port: u16) -> String {
    GSI_CONFIG_TEXT_TEMPLATE.replace("__KILLCONFIRM_PORT__", &port.to_string())
}

pub async fn shutdown(State(app_state): State<Arc<AppState>>) -> Json<HealthResponse> {
    let _ = app_state.shutdown_tx.send(());
    Json(HealthResponse {
        ok: true,
        service: "kill-confirm-gamebar",
    })
}

pub async fn register_ui_process(
    State(app_state): State<Arc<AppState>>,
    Json(request): Json<UiProcessRequest>,
) -> Result<Json<HealthResponse>, StatusCode> {
    if request.pid == 0 {
        return Err(StatusCode::BAD_REQUEST);
    }

    app_state.ui_process_ids.write().await.insert(request.pid);
    service_log(&format!("registered UI process pid={}", request.pid));
    Ok(Json(HealthResponse {
        ok: true,
        service: "kill-confirm-gamebar",
    }))
}

pub async fn unregister_ui_process(
    State(app_state): State<Arc<AppState>>,
    Json(request): Json<UiProcessRequest>,
) -> Result<Json<HealthResponse>, StatusCode> {
    if request.pid == 0 {
        return Err(StatusCode::BAD_REQUEST);
    }

    let should_stop = {
        let mut pids = app_state.ui_process_ids.write().await;
        pids.remove(&request.pid);
        service_log(&format!("unregistered UI process pid={}", request.pid));
        app_state.args.exit_with_ui && pids.is_empty()
    };
    if should_stop {
        service_log("last registered UI process closed; shutting down service");
        let _ = app_state.shutdown_tx.send(());
    }

    Ok(Json(HealthResponse {
        ok: true,
        service: "kill-confirm-gamebar",
    }))
}

#[derive(Debug, Deserialize)]
pub struct AudioDeviceRequest {
    pub device: String,
}

#[derive(Debug, Serialize)]
pub struct AudioDevicesResponse {
    pub devices: Vec<String>,
    pub selected: String,
    pub active: String,
}

pub async fn audio_devices(
    State(app_state): State<Arc<AppState>>,
) -> Result<Json<AudioDevicesResponse>, (axum::http::StatusCode, String)> {
    let devices = output_device_names().map_err(internal_server_error)?;
    let selected = app_state.selected_output_device_name.read().await.clone();
    let active = app_state.current_output_device_name.read().await.clone();
    Ok(Json(AudioDevicesResponse {
        devices,
        selected,
        active,
    }))
}

pub async fn set_audio_device(
    State(app_state): State<Arc<AppState>>,
    Json(request): Json<AudioDeviceRequest>,
) -> Result<Json<AudioDevicesResponse>, (axum::http::StatusCode, String)> {
    let requested = if request.device.trim().is_empty() {
        "default".to_string()
    } else {
        request.device.trim().to_string()
    };
    let (output_stream, active) =
        get_output_stream_with_name(&requested).map_err(internal_server_error)?;
    {
        let mut stream = app_state.stream_handle.write().await;
        *stream = output_stream;
    }
    {
        let mut selected = app_state.selected_output_device_name.write().await;
        *selected = requested.clone();
    }
    {
        let mut current = app_state.current_output_device_name.write().await;
        *current = active.clone();
    }
    service_log(&format!(
        "audio output device selected: {requested} -> {active}"
    ));
    let devices = output_device_names().map_err(internal_server_error)?;
    Ok(Json(AudioDevicesResponse {
        devices,
        selected: requested,
        active,
    }))
}

fn internal_server_error(error: anyhow::Error) -> (axum::http::StatusCode, String) {
    (
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        error.to_string(),
    )
}

pub async fn audio_reload(
    State(app_state): State<Arc<AppState>>,
) -> Result<Json<HealthResponse>, (axum::http::StatusCode, String)> {
    service_log("audio reload requested");
    let requested_device = app_state.selected_output_device_name.read().await.clone();
    let (output_stream, device_name) =
        get_output_stream_with_name(&requested_device).map_err(internal_server_error)?;

    {
        let mut stream_handle = app_state.stream_handle.write().await;
        *stream_handle = output_stream;
    }
    {
        let mut current_device = app_state.current_output_device_name.write().await;
        *current_device = device_name.clone();
    }

    service_log(&format!("audio output stream reloaded -> {device_name}"));
    Ok(Json(HealthResponse {
        ok: true,
        service: "kill-confirm-gamebar",
    }))
}

pub async fn audio_volume(
    State(app_state): State<Arc<AppState>>,
    Json(request): Json<VolumeRequest>,
) -> Json<HealthResponse> {
    let percent = request.percent.min(200);
    app_state.volume_percent.store(percent, Ordering::Relaxed);
    refresh_bomb_audio_volume(&app_state);
    service_log(&format!("audio volume set to {percent}%"));

    Json(HealthResponse {
        ok: true,
        service: "kill-confirm-gamebar",
    })
}
