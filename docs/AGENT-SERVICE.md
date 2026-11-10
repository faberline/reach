# ReachAgent 服務協定

ReachAgent 是 reach 之後要用固定身分的 App 執行的小服務。需要系統權限的動作（螢幕錄製、輔助使用）交給它，這樣權限算在 App 上，而不是算在 terminal 或 agent 的 shell 上（背景見 [BUILD.md](BUILD.md) 的「權限與簽章」）。

目前有協定、服務骨架（issue #33）與視窗擷取（#35）：App 包裝與簽章是 #34，無障礙快照是 #39，`cu-agent` 的路由是 #36。服務不讀無障礙樹、不送任何輸入事件，啟動時也不會要求任何權限；只有權限已是 `granted` 時，`capture` 與 `capture_all_windows` 才會擷取指定的單一視窗。

## 啟動與自我測試

```sh
sh build-agent.sh
target/debug/ReachAgent --serve --socket <絕對路徑> [--test-mode]
target/debug/ReachAgent --self-test
```

- `sh build-agent.sh` 建置 `target/debug/ReachAgent` 並執行 `--self-test`。
- `--serve --socket <路徑>`：監聽 Unix domain socket。路徑必須是絕對路徑、長度不超過 100 位元組，其父目錄必須屬於目前使用者且其他人不可寫。路徑已存在時，只有它是自己的 socket 才會被取代；其他檔案一律不動，並以 `path_not_socket` 結束。socket 檔的權限是 0600。
- `--test-mode`：不呼叫任何系統權限 API，三種權限固定回 `unknown`，`request_permissions` 什麼都不要求；因為 `screen_recording` 是 `unknown`，`capture` 與 `capture_all_windows` 一律回 `permission_denied`。CI 使用這個模式。
- `--self-test`：在暫時目錄的 socket 上以測試模式啟動服務，涵蓋所有方法與錯誤情境、超長行、目錄與檔案權限、不覆蓋既有檔案，再清除。擷取只用假後端（合成的 2×2 PNG），並在測試中把 `screen_recording` 暫時設為 `granted`。不需要任何權限，也不擷取螢幕。

服務一次處理一條連線，只接受與服務同一個使用者的連線（`getpeereid`），其他使用者收到 `peer_uid_mismatch` 後連線關閉。每條連線的讀取與寫入逾時各為 30 秒。

## 傳輸與格式

每個請求一行 JSON（以 `\n` 結尾），每個回應一行 JSON。一條連線可以連續送多行，依序回應。單行上限 65536 位元組；超過時回一則 `invalid_json` 並關閉該連線。

請求：

```json
{"version":1,"id":"<字串>","method":"describe"}
```

`params` 可省略（視為 `{}`）。`id` 必須是字串，原樣帶回。

成功：`{"version":1,"id":"…","ok":true,"result":{…}}`。

錯誤：`{"version":1,"id":"…或 null","ok":false,"error":{"code":"…","message":"…"}}`。`permission_denied` 另有 `error.permission` 與 `error.state`。

## 方法

| 方法 | params | result |
|---|---|---|
| `describe` | 無 | `app`、`app_version`、`protocol_version`、`methods`、`test_mode` |
| `permissions` | 無 | `accessibility`、`screen_recording`、`post_event`，值為 `granted`、`denied` 或 `unknown`（只預檢，不彈窗） |
| `request_permissions` | `{"permissions":["accessibility","screen_recording"]}` | `requested`（實際要求的名稱）與 `permissions`（三種狀態） |
| `capture` | `{"pid":<整數>,"window_id":<整數>,"image":"<絕對 .png 路徑>"}` | 擷取報告（見下），只在螢幕上的視窗中比對 |
| `capture_all_windows` | 同 `capture` | 同 `capture`，但在所有視窗（含不在螢幕上的）中比對；`window_scope` 為 `all_window_candidates` |

只有明確呼叫 `request_permissions` 才會向系統要求權限。`post_event` 不能要求（輸入維持停用，見 issue #5），含它的請求回 `not_requestable`。

### 擷取

- params 只能有 `pid`（1 到 2147483647 的 JSON 整數）、`window_id`（1 到 4294967295 的 JSON 整數）與 `image`（絕對路徑、以 `.png` 結尾、最長 1024 位元組、不含 NUL）；缺少、多出、型別錯誤或超出範圍都回 `invalid_params`，且先於權限檢查。
- 服務先檢查 `screen_recording`：不是 `granted` 就回 `permission_denied`（`error.permission` 為 `screen_recording`），這時不呼叫後端，也不建立任何檔案。服務自己不要求權限，也不彈窗。
- 只擷取 `pid` 與 `window_id` 都符合且唯一的視窗（`SCContentFilter(desktopIndependentWindow:)`），不擷取整個螢幕。擷取前後會比對視窗幾何與是否在螢幕上，不符就失敗。
- PNG 以排他方式建立（權限 0600，不覆寫既有檔案，不跟隨符號連結）。寫入失敗時服務會移除半成品；其他失敗之後該路徑是否留有檔案，呼叫端要自己檢查，服務不重試。整個擷取最多 30 秒，逾時回 `capture_failed`，並取消擷取工作（寫檔前會檢查取消，但已開始寫檔的那一刻無法中止）。
- result 欄位：`window_id`、`owner_pid`、`window_frame_points`、`filter_content_rect_points`（`x`、`y`、`width`、`height`）、`point_pixel_scale`、`image_width`、`image_height`、`capture_start_uptime_ns`、`capture_end_uptime_ns`、`capture_end_unix_seconds`、`image_path`、`capture_type`（`desktop_independent_window`）、`window_scope`、`onscreen_before`、`onscreen_after`、`occlusion_checked`（固定 `false`，沒有檢查遮擋）。欄位與舊的單張擷取 helper 相同，不含 `image_sha256`：雜湊與證據檔仍由 Rust 端依檔案計算（#36）。Rust 端的 `check_capture_result` 核對結果與請求一致。
- 真機擷取（`SystemCaptureBackend` 實際運作）尚未驗證：需要使用者建立憑證並授予螢幕錄製（issue #16、#21）。目前只有假後端的離線測試。

## 錯誤碼

| code | 何時 |
|---|---|
| `invalid_json` | 不是單行 JSON 物件、有重複鍵、超過上限或不是 UTF-8 |
| `missing_field` | 缺 `id`、`version` 或 `method`，或型別不對 |
| `version_mismatch` | `version` 不是 1 |
| `unknown_method` | 不在上表的方法 |
| `invalid_params` | `request_permissions` 的 `permissions` 缺少、為空、型別錯誤、名稱未知或重複；`capture`、`capture_all_windows` 的 params 缺少、多出、型別錯誤或超出範圍 |
| `not_requestable` | 要求 `post_event` |
| `peer_uid_mismatch` | 對端不是同一個使用者 |
| `permission_denied` | `capture`、`capture_all_windows` 在 `screen_recording` 不是 `granted` 時回傳；之後的 AX 方法（#39）會用到 `accessibility` |
| `capture_failed` | 擷取失敗：視窗找不到或不唯一、幾何或是否在螢幕上在擷取期間改變、尺寸不支援、輸出檔已存在或無法建立、逾時 30 秒、系統低於 macOS 14 |

缺少權限時不降級：方法回 `permission_denied`，並指出是哪一項權限與目前狀態。

Rust 端的同一份協定在 `src/agent_protocol.rs`（平台無關，有單元測試）；`ReachAgent.swift` 必須使用相同的常數與錯誤碼，由該模組的測試檢查。
