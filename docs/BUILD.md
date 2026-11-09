# 單獨建置通用 Computer Use

本儲存庫是通用 computer-use 程式，目前只支援 macOS，遊戲專用邏輯不在此處。請在儲存庫根目錄執行以下命令。

```sh
cargo build --locked --bin cu-agent
sh build-ax.sh
sh build-capture.sh
sh build-frame-status.sh
sh build-stream-image.sh
sh build-ocr.sh
```

Rust 第一次建置可能需要下載 `Cargo.lock` 指定的套件。已備妥套件時，可以在 `cargo build` 加上 `--offline`。Swift helper 位於 `target/debug`。它們依賴 macOS 系統框架與對應權限；建置成功不代表已取得權限。

```sh
printf '%s\n' '{"id":"check","method":"describe"}' | target/debug/cu-agent
cargo test --locked
```

`describe` 回報支援的單次 JSON 呼叫。詳見 [CLI 文件](AGENT-CLI.md)。helper 路徑與輸出路徑必須使用呼叫者目前環境中的絕對路徑。不要沿用其他機器的範例路徑。

目前框架提供唯讀視窗、無障礙、截圖、OCR 與證據；結果需要 Agent 覆核。背景輸入、游標隔離、焦點隔離及圖片到視窗的座標尚未驗證。一般操作維持停用。

2026-11-09 將本目錄複製至獨立的暫存目錄，排除 `target`，以離線 Cargo 執行完整預設測試。測試通過；部分原生記憶體事件測試按設計為 ignored。AX、單張擷取、影格狀態、串流圖片和 OCR helper 可在該副本建置；OCR 對既有圖片的測試在系統環境成功，一般沙箱回報錯誤。這只證明當次建置和有限測試，不代表輸入或跨機器權限已驗證。

部分歷史文件原本連結到來源專案的 `benchmark` 或 `screenshots`。這些證據未隨本庫攜帶，文件已改為純文字說明（「原始證據：來源專案 …」）。需保留來源專案或另行整理證據後，才能重現那些紀錄。來源與匯入紀錄見 [IMPORT-PROVENANCE.md](IMPORT-PROVENANCE.md)。

## 權限與簽章（設計備註，尚未實作）

macOS 的 TCC 權限（Accessibility、Screen Recording、事件送出）綁在 App 的簽章身分上。直接從 terminal 或 agent 的 shell 執行 CLI 時，權限會被算到上層程序（terminal、agent）。ad-hoc 簽章的 App 每次重新建置都會改變 cdhash，使用者必須重新授權，因此**重新建置會掉授權**。未來需要權限的動作應交給有固定 bundle id（建議 `dev.faberline.reach.*`）與穩定簽章的獨立 helper App。三種權限須分開回報：Accessibility、Screen Recording（`CGPreflightScreenCaptureAccess`）、事件送出（`CGPreflightPostEventAccess`）；缺任一項回報 unknown／denied，不得靜默降級。
