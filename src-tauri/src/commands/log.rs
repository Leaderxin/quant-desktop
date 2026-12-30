use std::path::{Path, PathBuf};

/// 前端日志落盘。
///
/// release 包里 webview 没有 devtools，前端 `console.*` 只存在于内存 —— 用户
/// 报障时拿不到任何界面侧的证据。这条命令把前端的 error/warn 与全局未捕获
/// 异常接进同一份日志文件（`[web]` 前缀）。
#[tauri::command]
pub fn log_event(level: String, message: String) {
    crate::logging::log_from_web(&level, &message);
}

fn ensure_zip_extension(path: &str) -> String {
    if path.to_ascii_lowercase().ends_with(".zip") {
        path.to_string()
    } else {
        format!("{path}.zip")
    }
}

/// 标准 CRC-32（IEEE 802.3，ZIP 用），按位实现。
///
/// 只为写一个 stored（不压缩）zip，不值得为此把 zip 依赖树拉进来 ——
/// 直接解压工具都能打开 stored 条目，日志本身也主要是文本。
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// 写一个只含 stored 条目的 ZIP。
///
/// 不依赖外部 zip crate（zip 9 的默认 features 会拉 aes 预发布版，在当前
/// lockfile 下解析不了）；格式是标准 ZIP：本地文件头 + 中央目录 + EOCD。
fn write_stored_zip(dest: &Path, entries: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    const LOCAL_HEADER_SIG: u32 = 0x0403_4b50;
    const CENTRAL_HEADER_SIG: u32 = 0x0201_4b50;
    const EOCD_SIG: u32 = 0x0605_4b50;
    // UTF-8 文件名标志；固定时间戳 1980-01-01 00:00，避免依赖本地时区转换。
    const FLAGS_UTF8: u16 = 0x0800;
    const DOS_DATE_1980_01_01: u16 = 0x0021;

    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;
        let offset = out.len() as u32;

        out.extend_from_slice(&LOCAL_HEADER_SIG.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&FLAGS_UTF8.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&DOS_DATE_1980_01_01.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes()); // compressed size
        out.extend_from_slice(&size.to_le_bytes()); // uncompressed size
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra length
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&CENTRAL_HEADER_SIG.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&FLAGS_UTF8.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&DOS_DATE_1980_01_01.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra length
        central.extend_from_slice(&0u16.to_le_bytes()); // comment length
        central.extend_from_slice(&0u16.to_le_bytes()); // disk number start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(&EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // this disk
    out.extend_from_slice(&0u16.to_le_bytes()); // central dir disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment length

    std::fs::write(dest, out)
}

/// 把当前日志与上一份轮转日志（`quant-desktop.log` / `.log.1`）打成 zip。
///
/// 以 `export-info.txt` 附带版本与导出时间，方便多个用户发来的包能区分。
/// 返回实际写进压缩包的文件名列表。
pub fn export_logs_to(log_dir: &Path, dest: &Path) -> Result<Vec<String>, String> {
    const LOG_FILES: [&str; 2] = ["quant-desktop.log", "quant-desktop.log.1"];

    let mut sources: Vec<(&str, PathBuf)> = Vec::new();
    for name in LOG_FILES {
        let path = log_dir.join(name);
        if path.is_file() {
            sources.push((name, path));
        }
    }
    if sources.is_empty() {
        return Err("未找到可导出的日志文件".to_string());
    }

    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                log::warn!("[log-export] failed to create dir {:?}: {}", parent, e);
                format!("创建目录失败: {e}")
            })?;
        }
    }

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut written = Vec::new();
    for (name, src) in &sources {
        let data = std::fs::read(src).map_err(|e| format!("读取日志 {name} 失败: {e}"))?;
        entries.push(((*name).to_string(), data));
        written.push((*name).to_string());
    }
    let info = format!(
        "QuantDesktop log export\nversion: {}\nplatform: {} {}\nexported_at_utc: {}\nfiles: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
        written.join(", "),
    );
    entries.push(("export-info.txt".to_string(), info.into_bytes()));

    if let Err(e) = write_stored_zip(dest, &entries) {
        // 写了一半的 zip 留着既占地方又容易被当成有效文件；清掉。
        let _ = std::fs::remove_file(dest);
        return Err(format!("写入压缩包失败: {e}"));
    }
    Ok(written)
}

/// 设置页「导出日志」：前端先弹原生保存对话框拿到目标路径，再调这里打包。
#[tauri::command]
pub fn export_logs(
    app_dir: tauri::State<'_, crate::AppDataDir>,
    path: String,
) -> Result<String, String> {
    let path = path.trim();
    if path.is_empty() {
        log::warn!("[log-export] rejected: empty path");
        return Err("保存路径为空".to_string());
    }
    let dest = ensure_zip_extension(path);
    let dest_path = PathBuf::from(&dest);
    let exported = export_logs_to(&app_dir.0, &dest_path).map_err(|e| {
        log::warn!("[log-export] failed: {}", e);
        e
    })?;
    log::info!("[log-export] exported {:?} to {:?}", exported, dest_path);
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "quant-desktop-logexport-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 测试用的 stored zip 解析器：只认本地文件头，读回条目内容并校验 CRC。
    fn read_stored_zip(path: &Path) -> Vec<(String, Vec<u8>)> {
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(&bytes[bytes.len() - 22..bytes.len() - 18], &0x0605_4b50u32.to_le_bytes());
        let mut offset = 0usize;
        let mut entries = Vec::new();
        while offset + 30 <= bytes.len()
            && u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
                == 0x0403_4b50
        {
            let method = u16::from_le_bytes(bytes[offset + 8..offset + 10].try_into().unwrap());
            let crc = u32::from_le_bytes(bytes[offset + 14..offset + 18].try_into().unwrap());
            let comp_size =
                u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap()) as usize;
            let uncomp_size =
                u32::from_le_bytes(bytes[offset + 22..offset + 26].try_into().unwrap()) as usize;
            let name_len =
                u16::from_le_bytes(bytes[offset + 26..offset + 28].try_into().unwrap()) as usize;
            let extra_len =
                u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
            let name_start = offset + 30;
            let data_start = name_start + name_len + extra_len;
            let data = bytes[data_start..data_start + uncomp_size].to_vec();
            assert_eq!(method, 0);
            assert_eq!(comp_size, uncomp_size);
            assert_eq!(crc, crc32(&data));
            entries.push((
                String::from_utf8(bytes[name_start..name_start + name_len].to_vec()).unwrap(),
                data,
            ));
            offset = data_start + uncomp_size;
        }
        entries
    }

    #[test]
    fn ensures_zip_extension() {
        assert_eq!(ensure_zip_extension("a/B.zip"), "a/B.zip");
        assert_eq!(ensure_zip_extension("a/B.ZIP"), "a/B.ZIP");
        assert_eq!(ensure_zip_extension("a/B"), "a/B.zip");
    }

    #[test]
    fn crc32_matches_known_vector() {
        // "123456789" 的 IEEE CRC-32 标准校验值
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn exports_current_and_rotated_logs_into_zip() {
        let dir = temp_dir("both");
        std::fs::write(dir.join("quant-desktop.log"), "current line\n").unwrap();
        std::fs::write(dir.join("quant-desktop.log.1"), "previous line\n").unwrap();
        let dest = dir.join("out/logs.zip");

        let exported = export_logs_to(&dir, &dest).unwrap();
        assert_eq!(exported, vec!["quant-desktop.log", "quant-desktop.log.1"]);

        let entries = read_stored_zip(&dest);
        let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "quant-desktop.log",
                "quant-desktop.log.1",
                "export-info.txt",
            ]
        );
        assert_eq!(entries[0].1, b"current line\n");
        assert_eq!(entries[1].1, b"previous line\n");
        assert!(String::from_utf8(entries[2].1.clone())
            .unwrap()
            .contains("QuantDesktop log export"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_missing_rotated_log() {
        let dir = temp_dir("only-current");
        std::fs::write(dir.join("quant-desktop.log"), "hello\n").unwrap();
        let dest = dir.join("logs.zip");

        assert_eq!(
            export_logs_to(&dir, &dest).unwrap(),
            vec!["quant-desktop.log"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_error_when_no_logs_exist() {
        let dir = temp_dir("none");
        let dest = dir.join("logs.zip");
        assert!(export_logs_to(&dir, &dest).is_err());
        assert!(!dest.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
