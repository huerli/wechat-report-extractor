use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tauri::{AppHandle, Emitter, Manager, State};
use toolbox_updater::{InstallOutcome, UpdaterConfig};

pub const UPDATER_CONFIG: UpdaterConfig = UpdaterConfig {
    slug: "wechat-report-extractor",
    asset_prefix: "wechat-report-extractor",
    release_api: "https://64.81.112.231:9443/wechat-report-extractor/latest.json",
    release_root: "https://64.81.112.231:9443/wechat-report-extractor/releases",
    repo_releases_url: "https://64.81.112.231:9443/wechat-report-extractor/",
    windows_ext: "msi",
    linux_ext: "deb",
    macos_ext: "dmg",
};

#[derive(Default)]
pub struct UpdateCancelState {
    active: Mutex<Option<Arc<AtomicBool>>>,
}

impl UpdateCancelState {
    fn start(&self) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        let mut guard = self.active.lock().unwrap();
        if let Some(prev) = guard.replace(flag.clone()) {
            prev.store(true, Ordering::SeqCst);
        }
        flag
    }

    fn cancel(&self) {
        let guard = self.active.lock().unwrap();
        if let Some(flag) = guard.as_ref() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn clear(&self, flag: &Arc<AtomicBool>) {
        let mut guard = self.active.lock().unwrap();
        if guard
            .as_ref()
            .map(|cur| Arc::ptr_eq(cur, flag))
            .unwrap_or(false)
        {
            *guard = None;
        }
    }
}

fn update_root(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("wechat-report-extractor"))
        .join("updates")
}

#[tauri::command]
pub async fn check_updates(app: AppHandle) -> Result<Value, String> {
    let version = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        toolbox_updater::check_update(&UPDATER_CONFIG, &version, &|| Ok(()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    cancel_state: State<'_, Arc<UpdateCancelState>>,
    version: String,
) -> Result<Value, String> {
    let cancel_state = cancel_state.inner().clone();
    let flag = cancel_state.start();
    let root = update_root(&app);
    let app_clone = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let check_cancel = || -> Result<(), String> {
            if flag.load(Ordering::SeqCst) {
                Err("已取消下载。".into())
            } else {
                Ok(())
            }
        };
        let result = toolbox_updater::download_update(
            &UPDATER_CONFIG,
            &root,
            &version,
            &check_cancel,
            &|progress| {
                let _ = app_clone.emit("wre-update-progress", progress);
            },
        );
        cancel_state.clear(&flag);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn cancel_update(cancel_state: State<'_, Arc<UpdateCancelState>>) {
    cancel_state.cancel();
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    version: String,
    installer_path: String,
) -> Result<(), String> {
    let root = update_root(&app);
    let app_clone = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let verified = toolbox_updater::verify_downloaded(
            &UPDATER_CONFIG,
            &root,
            &version,
            Path::new(&installer_path),
            &|| Ok(()),
        )?;
        let path = PathBuf::from(
            verified["installer_path"]
                .as_str()
                .ok_or("更新安装包路径无效")?,
        );
        match toolbox_updater::launch_installer(&UPDATER_CONFIG, &path)? {
            InstallOutcome::RestartApp => app_clone.request_restart(),
            InstallOutcome::ExitApp => app_clone.exit(0),
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}
