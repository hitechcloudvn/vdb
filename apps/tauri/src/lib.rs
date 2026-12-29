use std::sync::Mutex;
use tauri::{Emitter, Manager, State};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_opener::OpenerExt;

/// Đường dẫn đăng nhập nhận được khi giao diện chưa kịp lắng nghe.
#[derive(Default)]
struct Pending(Mutex<Option<String>>);

#[tauri::command]
fn take_deep_link(p: State<Pending>) -> Option<String> {
    p.0.lock().ok()?.take()
}

/// Chỉ mở trang web, không mở file hay ứng dụng khác.
#[tauri::command]
fn open_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let u = tauri::Url::parse(&url).map_err(|e| e.to_string())?;
    if !matches!(u.scheme(), "https" | "http") {
        return Err("chỉ mở được địa chỉ web".into());
    }
    app.opener().open_url(u.as_str(), None::<&str>).map_err(|e| e.to_string())
}

fn received(app: &tauri::AppHandle, urls: Vec<tauri::Url>) {
    let Some(url) = urls.into_iter().next().map(String::from) else { return };
    if let Ok(mut p) = app.state::<Pending>().0.lock() {
        *p = Some(url.clone());
    }
    let _ = app.emit("deep-link", url);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let b = tauri::Builder::default();
    // Phải đăng ký đầu tiên: trên Windows và Linux, deep link mở tiến trình thứ hai.
    #[cfg(desktop)]
    let b = b.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.set_focus();
        }
    }));
    b.plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Pending::default())
        .invoke_handler(tauri::generate_handler![take_deep_link, open_url])
        .setup(|app| {
            // Bản AppImage và bản chưa cài không có trình cài đặt đăng ký giao thức hộ.
            #[cfg(any(target_os = "linux", windows))]
            let _ = app.deep_link().register_all();
            let h = app.handle().clone();
            if let Ok(Some(urls)) = app.deep_link().get_current() {
                received(&h, urls);
            }
            app.deep_link().on_open_url(move |e| received(&h, e.urls()));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("không khởi động được ứng dụng");
}
