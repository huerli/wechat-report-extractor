use crate::image_slice::{compute_slice_count, encode_jpeg_data_url, sha256_hex};
use crate::models::{AppSettings, ImageInspectResult};
use chrono::Local;
use image::{DynamicImage, RgbaImage};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter};

pub fn write_clipboard_text(text: &str) -> Result<(), String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("无法访问系统剪贴板：{e}"))?;
    clipboard
        .set_text(text.to_string())
        .map_err(|e| format!("写入剪贴板失败：{e}"))
}

pub fn read_clipboard_text() -> Result<String, String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("无法访问系统剪贴板：{e}"))?;
    clipboard
        .get_text()
        .map_err(|e| format!("剪贴板中无可用文本：{e}"))
}

pub fn read_clipboard_image(
    max_slice_height: u32,
    overlap: u32,
) -> Result<ImageInspectResult, String> {
    let mut clipboard =
        arboard::Clipboard::new().map_err(|e| format!("无法访问系统剪贴板：{e}"))?;
    let img = clipboard
        .get_image()
        .map_err(|_| "剪贴板中当前没有图片，请先在微信中截图并复制。".to_string())?;

    let width = img.width as u32;
    let height = img.height as u32;
    let raw = img.bytes.into_owned();
    let hash = sha256_hex(&raw);

    let rgba = RgbaImage::from_raw(width, height, raw)
        .ok_or_else(|| "剪贴板图片像素数据无效。".to_string())?;
    let dyn_img = DynamicImage::ImageRgba8(rgba);
    let data_url = encode_jpeg_data_url(&dyn_img, 90)?;
    let slice_count = compute_slice_count(height, max_slice_height, overlap);
    let name = format!("微信截图_{}.jpg", Local::now().format("%H%M%S"));

    Ok(ImageInspectResult {
        name,
        width,
        height,
        slice_count,
        hash,
        data_url,
    })
}

pub struct ClipboardMonitor {
    enabled: Arc<AtomicBool>,
    last_hash: Arc<Mutex<Option<String>>>,
}

impl Default for ClipboardMonitor {
    fn default() -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(false)),
            last_hash: Arc::new(Mutex::new(None)),
        }
    }
}

impl ClipboardMonitor {
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        self.enabled.store(false, Ordering::SeqCst);
    }

    pub fn set_enabled(
        &self,
        enabled: bool,
        app: AppHandle,
        settings: Arc<Mutex<AppSettings>>,
    ) -> bool {
        let was_enabled = self.enabled.swap(enabled, Ordering::SeqCst);
        if enabled && !was_enabled {
            if let Ok(mut cb) = arboard::Clipboard::new() {
                if let Ok(img) = cb.get_image() {
                    let h = sha256_hex(&img.bytes);
                    *self.last_hash.lock().unwrap() = Some(h);
                }
            }

            let flag = self.enabled.clone();
            let last_hash = self.last_hash.clone();
            thread::spawn(move || {
                while flag.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(900));
                    if !flag.load(Ordering::SeqCst) {
                        break;
                    }
                    let (max_h, overlap) = {
                        let s = settings.lock().unwrap();
                        (s.ai.max_slice_height, s.ai.slice_overlap)
                    };
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        if let Ok(img) = cb.get_image() {
                            let width = img.width as u32;
                            let height = img.height as u32;
                            let raw = img.bytes.into_owned();
                            if width < 40 || height < 40 {
                                continue;
                            }
                            let hash = sha256_hex(&raw);
                            let mut prev = last_hash.lock().unwrap();
                            if prev.as_deref() == Some(hash.as_str()) {
                                continue;
                            }
                            *prev = Some(hash.clone());
                            drop(prev);

                            if let Some(rgba) = RgbaImage::from_raw(width, height, raw) {
                                let dyn_img = DynamicImage::ImageRgba8(rgba);
                                if let Ok(data_url) = encode_jpeg_data_url(&dyn_img, 90) {
                                    let slice_count = compute_slice_count(height, max_h, overlap);
                                    let payload = ImageInspectResult {
                                        name: format!(
                                            "自动捕获_{}.jpg",
                                            Local::now().format("%H%M%S")
                                        ),
                                        width,
                                        height,
                                        slice_count,
                                        hash,
                                        data_url,
                                    };
                                    let _ = app.emit("clipboard-image-captured", payload);
                                }
                            }
                        }
                    }
                }
            });
        }
        enabled
    }
}
