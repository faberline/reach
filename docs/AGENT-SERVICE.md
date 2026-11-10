# ReachAgent 服務協定

ReachAgent 是 reach 之後要用固定身分的 App 執行的小服務。需要系統權限的動作（螢幕錄製、輔助使用）交給它，這樣權限算在 App 上，而不是算在 terminal 或 agent 的 shell 上（背景見 [BUILD.md](BUILD.md) 的「權限與簽章」）。

目前只有協定與服務骨架（issue #33）：App 包裝與簽章是 #34，視窗擷取與無障礙快照是 #35，`cu-agent` 的路由是 #36。這個骨架不擷取螢幕、不讀無障礙樹、不送任何輸入事件，啟動時也不會要求任何權限。

## 啟動與自我測試

```sh
sh build-agent.sh
target/debug/ReachAgent --serve --socket <絕對路徑> [--test-mode]
target/debug/ReachAgent --self-test
```

- `sh build-agent.sh` 建置 `target/debug/ReachAgent` 並執行 `--self-test`。
- `--serve --socket <路徑>`：監聽 Unix domain socket。路徑必須是絕對路徑、長度不超過 100 位元組，其父目錄必須屬於目前使用者且其他人不可寫。路徑已存在時，只有它是自己的 socket 才會被取代；其他檔案一律不動，並以 `path_not_socket` 結束。socket 檔的權限是 0600。
- `--test-mode`：不呼叫任何系統權限 API，三種權限固定回 `unknown`，`request_permissions` 什麼都不要求。CI 使用這個模式。
- `--self-test`：在暫時目錄的 socket 上以測試模式啟動服務，涵蓋所有方法與錯誤情境、超長行、目錄與檔案權限、不覆蓋既有檔案，再清除。不需要任何權限，也不擷取螢幕。

服務一次處理一條連線，只接受與服務同一個使用者的連線（`getpeereid`），其他使用者收到 `peer_uid_mismatch` 後連線關閉。讀取逾時為 30 秒。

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

只有明確呼叫 `request_permissions` 才會向系統要求權限。`post_event` 不能要求（輸入維持停用，見 issue #5），含它的請求回 `not_requestable`。

## 錯誤碼

| code | 何時 |
|---|---|
| `invalid_json` | 不是單行 JSON 物件、有重複鍵、超過上限或不是 UTF-8 |
| `missing_field` | 缺 `id`、`version` 或 `method`，或型別不對 |
| `version_mismatch` | `version` 不是 1 |
| `unknown_method` | 不在上表的方法 |
| `invalid_params` | `request_permissions` 的 `permissions` 缺少、為空、型別錯誤、名稱未知或重複 |
| `not_requestable` | 要求 `post_event` |
| `peer_uid_mismatch` | 對端不是同一個使用者 |
| `permission_denied` | 需要某個權限的方法在該權限不是 `granted` 時使用；目前沒有方法需要權限，之後的擷取與 AX 方法會用到 |

缺少權限時不降級：方法回 `permission_denied`，並指出是哪一項權限與目前狀態。

Rust 端的同一份協定在 `src/agent_protocol.rs`（平台無關，有單元測試）；`ReachAgent.swift` 必須使用相同的常數與錯誤碼，由該模組的測試檢查。
