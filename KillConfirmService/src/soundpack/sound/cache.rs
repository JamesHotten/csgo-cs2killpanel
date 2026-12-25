const BATTLEFIELD_2042_KILL_AUDIO_DELAY_MS: u64 = 100;
const BOMB_TIMER_AUDIO_FILE: &str = "sounds/dagoujiao/common.wav";
const BOMB_EXPLODED_AUDIO_FILE: &str = "sounds/dagoujiao/epic.wav";
const BOMB_DEFUSED_AUDIO_FILE: &str = "sounds/dagoujiao/jiaojiaojiao.wav";
const BOMB_TIMER_SECONDS: u64 = 40;
const BOMB_TIMER_SPEED_REFRESH_MS: u64 = 50;
const BOMB_TIMER_FALLBACK_REPEAT_MS: u64 = 1000;
const BOMB_TIMER_MINIMUM_REPEAT_MS: u64 = 50;
const AUDIO_CACHE_EXTENSIONS: [&str; 3] = ["wav", "mp3", "m4a"];

const AUDIO_LIMIT: usize = 48 * 1024 * 1024;
const MAX_SAMPLES: usize = 192_000;
struct AudioEntry {
    bytes: Arc<[u8]>,
    modified: Option<std::time::SystemTime>,
    decoded: Option<rodio::buffer::SamplesBuffer>,
    size: usize,
    touched: Instant,
}

#[derive(Default)]
struct AudioCache {
    files: HashMap<String, AudioEntry>,
    size: usize,
}

impl AudioCache {
    fn remove(&mut self, key: &str) {
        if let Some(entry) = self.files.remove(key) {
            self.size -= entry.size;
        }
    }

    fn trim(&mut self) {
        while self.size > AUDIO_LIMIT || self.files.len() > 256 {
            let Some(oldest) = self
                .files
                .iter()
                .min_by_key(|(_, v)| v.touched)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.remove(&oldest);
        }
    }
}

static AUDIO_BYTES_CACHE: OnceLock<RwLock<AudioCache>> = OnceLock::new();

fn bomb_timer_speed_at_elapsed(
    elapsed: Duration,
    initial_speed_percent: u32,
    final_speed_percent: u32,
) -> Option<f32> {
    if elapsed >= Duration::from_secs(BOMB_TIMER_SECONDS) {
        return None;
    }
    let progress = elapsed.as_secs_f32() / BOMB_TIMER_SECONDS as f32;
    let initial = initial_speed_percent.clamp(25, 400) as f32 / 100.0;
    let final_speed = final_speed_percent.clamp(25, 400) as f32 / 100.0;
    Some(initial + (final_speed - initial) * progress.clamp(0.0, 1.0))
}

fn audio_bytes_cache() -> &'static RwLock<AudioCache> {
    AUDIO_BYTES_CACHE.get_or_init(|| RwLock::new(AudioCache::default()))
}

fn normalize_audio_cache_key(file_name: &str) -> String {
    file_name.replace('\\', "/").to_ascii_lowercase()
}

async fn read_audio_bytes(file_name: &str) -> Result<Arc<[u8]>> {
    let cache_key = normalize_audio_cache_key(file_name);
    // Installed relative sounds are immutable. Custom files can be replaced in place.
    let mutable = Path::new(file_name).is_absolute() || !cache_key.starts_with("sounds/");
    let metadata = if mutable {
        Some(tokio::fs::metadata(file_name).await?)
    } else {
        None
    };
    let modified = metadata.as_ref().and_then(|m| m.modified().ok());
    if let Ok(mut cache) = audio_bytes_cache().write() {
        if let Some(entry) = cache.files.get_mut(&cache_key) {
            if !mutable
                || (modified.is_some()
                    && entry.modified == modified
                    && metadata
                        .as_ref()
                        .is_some_and(|m| m.len() == entry.bytes.len() as u64))
            {
                entry.touched = Instant::now();
                return Ok(entry.bytes.clone());
            }
            cache.remove(&cache_key);
        }
    }

    let data = tokio::fs::read(file_name)
        .await
        .with_context(|| format!("failed to read audio file: {file_name}"))?;
    let bytes: Arc<[u8]> = Arc::from(data.into_boxed_slice());
    if bytes.len() <= AUDIO_LIMIT / 4
        && let Ok(mut cache) = audio_bytes_cache().write()
    {
        cache.remove(&cache_key);
        cache.size += bytes.len();
        cache.files.insert(
            cache_key,
            AudioEntry {
                size: bytes.len(),
                bytes: bytes.clone(),
                modified,
                decoded: None,
                touched: Instant::now(),
            },
        );
        cache.trim();
    }

    Ok(bytes)
}

async fn playback_source(file_name: &str) -> Result<Box<dyn Source<Item = f32> + Send>> {
    let bytes = read_audio_bytes(file_name).await?;
    let key = normalize_audio_cache_key(file_name);
    if let Ok(cache) = audio_bytes_cache().read()
        && let Some(entry) = cache.files.get(&key)
        && Arc::ptr_eq(&entry.bytes, &bytes)
        && let Some(source) = &entry.decoded
    {
        return Ok(Box::new(source.clone()));
    }
    let decoder = || {
        rodio::Decoder::new(BufReader::new(Cursor::new(bytes.clone())))
            .with_context(|| format!("failed to decode file: {file_name:?}"))
    };
    let source = decoder()?;
    // Keep long/variable streams on the original decoder path.
    if !key.ends_with(".wav") || bytes.len() > 384_000 {
        return Ok(Box::new(source));
    }
    let channels = source.channels();
    let rate = source.sample_rate();
    let samples: Vec<_> = source.take(MAX_SAMPLES + 1).collect();
    if samples.is_empty() || samples.len() > MAX_SAMPLES || channels == 0 || rate == 0 {
        return Ok(Box::new(decoder()?));
    }
    let cost = samples.len() * std::mem::size_of::<f32>();
    let buffer = rodio::buffer::SamplesBuffer::new(channels, rate, samples);
    if let Ok(mut cache) = audio_bytes_cache().write()
        && let Some(entry) = cache.files.get_mut(&key)
        && Arc::ptr_eq(&entry.bytes, &bytes)
        && entry.decoded.is_none()
    {
        entry.decoded = Some(buffer.clone());
        entry.size += cost;
        cache.size += cost;
        cache.trim();
    }
    Ok(Box::new(buffer))
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    #[tokio::test]
    async fn cached_wav_restarts_and_reloads_edited_audio() {
        let path = std::env::temp_dir().join(format!(
            "kc-wave-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let file = path.to_str().unwrap();
        for count in [256u32, 512] {
            let mut wav = b"RIFF".to_vec();
            wav.extend((36 + count * 2).to_le_bytes());
            wav.extend(b"WAVEfmt ");
            wav.extend(16u32.to_le_bytes());
            wav.extend([1, 0, 1, 0]);
            wav.extend(8000u32.to_le_bytes());
            wav.extend(16000u32.to_le_bytes());
            wav.extend([2, 0, 16, 0]);
            wav.extend(b"data");
            wav.extend((count * 2).to_le_bytes());
            for i in 0..count {
                wav.extend((i as i16).to_le_bytes());
            }
            std::fs::write(&path, &wav).unwrap();
            let original: Vec<_> = rodio::Decoder::new(Cursor::new(wav)).unwrap().collect();
            assert_eq!(original.len(), count as usize);
            for _ in 0..2 {
                let audio = playback_source(file).await.unwrap();
                assert_eq!((audio.channels(), audio.sample_rate()), (1, 8000));
                assert_eq!(audio.collect::<Vec<_>>(), original);
            }
            assert!(
                audio_bytes_cache().read().unwrap().files[&normalize_audio_cache_key(file)]
                    .decoded
                    .is_some()
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn trim_keeps_playing_handles_alive() {
        let mut cache = AudioCache::default();
        let playing: Arc<[u8]> = Arc::from([7u8]);
        for i in 0..300 {
            cache.files.insert(
                i.to_string(),
                AudioEntry {
                    bytes: playing.clone(),
                    size: 1,
                    decoded: None,
                    modified: None,
                    touched: Instant::now() + Duration::from_millis(i),
                },
            );
            cache.size += 1;
        }
        cache.trim();
        assert_eq!(cache.size, 256);
        assert!(!cache.files.contains_key("0"));
        cache.files.get_mut("299").unwrap().size += AUDIO_LIMIT;
        cache.size += AUDIO_LIMIT;
        cache.trim();
        assert_eq!(cache.size, 0);
        assert_eq!(playing[0], 7);
    }
}

pub async fn warm_audio_cache(app_state: Arc<AppState>) {
    let base_dir = {
        let preset = app_state.preset.read().await;
        preset.base_dir.clone()
    };

    if let Ok(mut entries) = tokio::fs::read_dir(&base_dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            if !is_supported_audio_path(&path) {
                continue;
            }

            if let Some(path_text) = path.to_str() {
                if app_state.preset.read().await.base_dir != base_dir {
                    return;
                }
                if entry.metadata().await.is_ok_and(|m| m.len() <= 384_000) {
                    let _ = playback_source(path_text).await;
                    tokio::task::yield_now().await;
                }
            }
        }
    }

    let bomb_paths = app_state
        .bomb_audio_paths
        .lock()
        .map(|paths| {
            (
                paths.timer.clone(),
                paths.exploded.clone(),
                paths.defused.clone(),
            )
        })
        .unwrap_or_default();
    for file_name in [
        resolve_bomb_audio_path(BOMB_TIMER_AUDIO_FILE, &bomb_paths.0),
        resolve_bomb_audio_path(BOMB_EXPLODED_AUDIO_FILE, &bomb_paths.1),
        resolve_bomb_audio_path(BOMB_DEFUSED_AUDIO_FILE, &bomb_paths.2),
    ] {
        let _ = read_audio_bytes(&file_name).await;
    }
}
