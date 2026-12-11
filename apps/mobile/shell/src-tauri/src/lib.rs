//! bod Android 壳的第一层：只有窗口与连接状态，不启动本机宿主。
//!
//! 移动端不打开业务 SQLite（ADR-0011）；后续连接层只调用宿主 `/api/v1/*`。
//! 当前版本先提供可安装壳与稳定的桥接面，宿主地址/会话配置在下一步接入。

use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct MobileConnectionStatus {
    pub connected: bool,
    pub address: Option<String>,
    pub detail: String,
}

#[tauri::command]
fn connection_status() -> MobileConnectionStatus {
    MobileConnectionStatus {
        connected: false,
        address: None,
        detail: "Android 壳已启动；尚未配置宿主地址和主体会话".to_string(),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![connection_status])
        .run(tauri::generate_context!())
        .expect("Tauri Android 应用构建失败");
}
