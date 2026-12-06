#!/usr/bin/env python3
"""影片安全修補：讓「影片解碼器內部出錯」不再造成整個程式閃退，並新增 I 鍵顯示影片資訊（診斷用）。

用法（在專案根目錄執行）：
    python tools/patch-video-safety.py            # 修改 src/main.rs（先備份成 src/main.rs.bak）
    python tools/patch-video-safety.py --check    # 只檢查能不能套用，不修改檔案

做了什麼：
  1. 開啟影片（Player::new）、畫面更新（process_state）、關閉影片（stop / 釋放）都包上 catch_unwind，
     解碼器（egui-video / ffmpeg-the-third）內部 panic 時，會關掉播放器並顯示提示，而不是整個程式閃退。
  2. 影片播放時按 I：顯示這支影片的容器格式、影格率、時間基準、長度（用來查「播放速度太快」之類的問題）。
重複執行是安全的（已套用過會直接跳過）。
"""
import pathlib, re, sys

MARK = "[video-safety]"


def die(msg):
    sys.exit("錯誤：" + msg)


EDITS = []


def edit(name, pattern, repl):
    EDITS.append((name, re.compile(pattern, re.S), repl))


# 1) 開啟影片：Player::new 包 catch_unwind
edit(
    "open_video",
    r"([ \t]*)match egui_video::Player::new\(&self\.egui_ctx, &path_text\) \{",
    lambda m: (
        f"{m.group(1)}// {MARK} 解碼器初始化時內部出錯也不要讓整個程式閃退\n"
        f"{m.group(1)}let created = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{\n"
        f"{m.group(1)}    egui_video::Player::new(&self.egui_ctx, &path_text)\n"
        f"{m.group(1)}}}));\n"
        f"{m.group(1)}let created = match created {{\n"
        f"{m.group(1)}    Ok(result) => result,\n"
        f"{m.group(1)}    Err(_) => {{\n"
        f"{m.group(1)}        self.status = \"無法開啟影片：解碼器發生內部錯誤\".to_string();\n"
        f"{m.group(1)}        self.book_path = None;\n"
        f"{m.group(1)}        return;\n"
        f"{m.group(1)}    }}\n"
        f"{m.group(1)}}};\n"
        f"{m.group(1)}match created {{"
    ),
)

# 2) 關閉影片：stop 與釋放都包起來
edit(
    "close_book",
    r"([ \t]*)if let Some\(player\) = self\.video_player\.as_mut\(\) \{\s*player\.stop\(\);\s*\}\s*self\.video_player = None;",
    lambda m: (
        f"{m.group(1)}// {MARK} 內部出過錯的播放器，停止與釋放時也可能再出錯，所以都包起來\n"
        f"{m.group(1)}if let Some(player) = self.video_player.as_mut() {{\n"
        f"{m.group(1)}    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| player.stop()));\n"
        f"{m.group(1)}}}\n"
        f"{m.group(1)}let old_player = self.video_player.take();\n"
        f"{m.group(1)}let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || drop(old_player)));"
    ),
)

# 3) 中央區：宣告旗標
edit(
    "declare_flag",
    r"([ \t]*)egui::CentralPanel::default\(\)",
    lambda m: (
        f"{m.group(1)}let mut video_panicked = false; // {MARK}\n"
        f"{m.group(1)}egui::CentralPanel::default()"
    ),
)

# 4) 中央區：process_state 包 catch_unwind
edit(
    "process_state",
    r"([ \t]*)player\.process_state\(\);",
    lambda m: (
        f"{m.group(1)}// {MARK} 解碼器內部 panic 時，標記起來，等這一幀結束後關閉播放器\n"
        f"{m.group(1)}if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| player.process_state()))\n"
        f"{m.group(1)}    .is_err()\n"
        f"{m.group(1)}{{\n"
        f"{m.group(1)}    video_panicked = true;\n"
        f"{m.group(1)}    return;\n"
        f"{m.group(1)}}}"
    ),
)

# 5) update 結尾前：處理旗標
edit(
    "handle_flag",
    r"([ \t]*)// 影片音量有變動",
    lambda m: (
        f"{m.group(1)}if video_panicked {{\n"
        f"{m.group(1)}    // {MARK} 影片解碼器內部發生錯誤（常見於格式特殊的 AVI / MPG）：關掉播放器並提示\n"
        f"{m.group(1)}    self.close_book();\n"
        f"{m.group(1)}    self.notice = Some((\n"
        f"{m.group(1)}        \"這部影片無法播放（解碼器發生內部錯誤）\".to_string(),\n"
        f"{m.group(1)}        Instant::now(),\n"
        f"{m.group(1)}    ));\n"
        f"{m.group(1)}}}\n"
        f"{m.group(1)}// 影片音量有變動"
    ),
)

# 6) I 鍵：顯示影片資訊
edit(
    "info_key",
    r"([ \t]*)if key\(egui::Key::Space\) \{\s*self\.toggle_video_playback\(\);",
    lambda m: (
        f"{m.group(1)}// {MARK} I：顯示影片資訊（診斷用）\n"
        f"{m.group(1)}if key(egui::Key::I) {{\n"
        f"{m.group(1)}    if let Some(path) = self.book_path.clone() {{\n"
        f"{m.group(1)}        let text = probe_video_info(&path)\n"
        f"{m.group(1)}            .unwrap_or_else(|| \"讀不到影片資訊\".to_string());\n"
        f"{m.group(1)}        eprintln!(\"影片資訊：{{text}}\");\n"
        f"{m.group(1)}        self.notice = Some((format!(\"影片資訊：{{text}}\"), Instant::now()));\n"
        f"{m.group(1)}    }}\n"
        f"{m.group(1)}}}\n"
        f"{m.group(1)}if key(egui::Key::Space) {{\n"
        f"{m.group(1)}    self.toggle_video_playback();"
    ),
)

# 7) probe_video_info 函式
PROBE = '''/// @@MARK@@ 診斷用：讀出影片的容器、影格率、時間基準與長度（影片播放時按 I 顯示）
fn probe_video_info(path: &Path) -> Option<String> {
    ffmpeg::init().ok()?;
    let input = ffmpeg::format::input(&path).ok()?;
    let stream = input.streams().best(ffmpeg::media::Type::Video)?;
    let avg = stream.avg_frame_rate();
    let real = stream.rate();
    let tb = stream.time_base();
    let seconds = input.duration() as f64 / 1_000_000.0;
    Some(format!(
        "容器={}，avg_fps={}/{}，r_fps={}/{}，time_base={}/{}，長度={:.1}秒",
        input.format().name(),
        avg.numerator(),
        avg.denominator(),
        real.numerator(),
        real.denominator(),
        tb.numerator(),
        tb.denominator(),
        seconds
    ))
}

'''.replace("@@MARK@@", MARK)
edit(
    "probe_fn",
    r"([ \t]*)fn is_image_name\(",
    lambda m: PROBE + f"{m.group(1)}fn is_image_name(",
)


def main():
    check = "--check" in sys.argv
    path = pathlib.Path("src/main.rs")
    if not path.exists():
        die("找不到 src/main.rs：請在專案根目錄執行這個腳本。")
    raw = path.read_bytes().decode("utf-8")
    crlf = "\r\n" in raw
    text = raw.replace("\r\n", "\n")
    if MARK in text:
        print("已經套用過這個修補，不需要再做一次。")
        return
    for name, pat, repl in EDITS:
        n = len(pat.findall(text))
        if n != 1:
            die(f"修改點「{name}」找到 {n} 個符合的位置（應該剛好 1 個）。檔案內容和預期不同，沒有做任何修改。"
                f"請把這行錯誤貼給協助你的人。")
    if check:
        print("檢查通過：七個修改點都找得到，可以套用。")
        return
    for name, pat, repl in EDITS:
        text = pat.sub(repl, text, count=1)
    # 括號平衡的基本檢查（原檔與修改後的差距應該一致）
    def bal(s):
        return (s.count("{") - s.count("}"), s.count("(") - s.count(")"))
    if bal(text) != bal(raw.replace("\r\n", "\n")):
        die("修改後括號數量與原檔不一致，已放棄，沒有寫入。")
    bak = path.with_suffix(".rs.bak")
    bak.write_bytes(raw.encode("utf-8"))
    out = text.replace("\n", "\r\n") if crlf else text
    path.write_bytes(out.encode("utf-8"))
    print(f"完成。原檔已備份為 {bak}。請執行 cargo build --release 編譯測試。")


if __name__ == "__main__":
    main()
