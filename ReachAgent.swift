import ApplicationServices
import CoreGraphics
import Foundation

// ReachAgent service skeleton (issue #33). It listens on a Unix domain socket and speaks the
// line-based JSON protocol described in docs/AGENT-SERVICE.md. It never captures the screen,
// reads no accessibility tree, posts no input event and asks for no permission at start-up.

let protocolVersion = 1
let appVersion = "0.1.0"
let methods = ["describe", "permissions", "request_permissions"]
let permissionNames = ["accessibility", "screen_recording", "post_event"]
let maxLineBytes = 65536
let maxSocketPathBytes = 100

struct AgentError: Error {
    let code: String
    let message: String
    var permission: String? = nil
    var state: String? = nil
    init(_ code: String, _ message: String) {
        self.code = code
        self.message = message
    }
}

// MARK: - Permissions

protocol PermissionProvider {
    /// True only for the provider that may ask the system for a permission.
    var performsRequests: Bool { get }
    /// Pre-flight only; never shows a prompt.
    func current() -> [String: String]
    func request(_ names: [String]) -> [String: String]
}

struct SystemPermissionProvider: PermissionProvider {
    let performsRequests = true

    func current() -> [String: String] {
        func state(_ granted: Bool) -> String { granted ? "granted" : "denied" }
        return [
            "accessibility": state(AXIsProcessTrusted()),
            "screen_recording": state(CGPreflightScreenCaptureAccess()),
            "post_event": state(CGPreflightPostEventAccess()),
        ]
    }

    /// Only called by an explicit `request_permissions`. `post_event` is never requested.
    func request(_ names: [String]) -> [String: String] {
        if names.contains("accessibility") {
            let options = ["AXTrustedCheckOptionPrompt": true] as CFDictionary
            _ = AXIsProcessTrustedWithOptions(options)
        }
        if names.contains("screen_recording") {
            _ = CGRequestScreenCaptureAccess()
        }
        return current()
    }
}

/// Used by --self-test and --test-mode: no system permission API is called.
struct TestPermissionProvider: PermissionProvider {
    let performsRequests = false
    func current() -> [String: String] {
        ["accessibility": "unknown", "screen_recording": "unknown", "post_event": "unknown"]
    }
    func request(_ names: [String]) -> [String: String] { current() }
}

/// A method that needs a permission runs only when it is granted. No method needs one yet.
func requirePermission(_ name: String, in set: [String: String]) throws {
    let state = set[name] ?? "unknown"
    if state != "granted" {
        var error = AgentError("permission_denied", "\(name) is \(state)")
        error.permission = name
        error.state = state
        throw error
    }
}

// MARK: - Protocol

func jsonLine(_ object: [String: Any]) -> String {
    let data = try! JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    return String(data: data, encoding: .utf8)!
}

func okLine(_ id: String, _ result: [String: Any]) -> String {
    jsonLine(["version": protocolVersion, "id": id, "ok": true, "result": result])
}

func errorLine(_ id: String?, _ error: AgentError) -> String {
    var body: [String: Any] = ["code": error.code, "message": error.message]
    if let permission = error.permission { body["permission"] = permission }
    if let state = error.state { body["state"] = state }
    return jsonLine([
        "version": protocolVersion, "id": id as Any? ?? NSNull(), "ok": false, "error": body,
    ])
}

/// True when any JSON object in the text names a key twice (JSONSerialization hides this).
func hasDuplicateKeys(_ text: String) -> Bool {
    struct Frame {
        var isObject: Bool
        var keys: Set<String> = []
        var expectKey: Bool
    }
    var stack: [Frame] = []
    let chars = Array(text.unicodeScalars)
    var i = 0
    while i < chars.count {
        let c = chars[i]
        switch c {
        case "{":
            stack.append(Frame(isObject: true, expectKey: true))
            i += 1
        case "[":
            stack.append(Frame(isObject: false, expectKey: false))
            i += 1
        case "}", "]":
            if !stack.isEmpty { stack.removeLast() }
            i += 1
        case ",":
            if var top = stack.popLast() {
                if top.isObject { top.expectKey = true }
                stack.append(top)
            }
            i += 1
        case "\"":
            var raw = ""
            var j = i + 1
            while j < chars.count && chars[j] != "\"" {
                if chars[j] == "\\" {
                    raw.unicodeScalars.append(chars[j])
                    j += 1
                }
                if j < chars.count { raw.unicodeScalars.append(chars[j]) }
                j += 1
            }
            i = j + 1
            if var top = stack.popLast() {
                if top.isObject && top.expectKey {
                    let decoded =
                        (try? JSONSerialization.jsonObject(
                            with: Data(("\"" + raw + "\"").utf8), options: [.fragmentsAllowed])
                            as? String) ?? raw
                    if !top.keys.insert(decoded).inserted { return true }
                    top.expectKey = false
                }
                stack.append(top)
            }
        default:
            i += 1
        }
    }
    return false
}

func isPlainInteger(_ value: Any?) -> Int? {
    guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else {
        return nil
    }
    let type = String(cString: number.objCType)
    if type == "d" || type == "f" { return nil }
    return number.intValue >= 0 ? number.intValue : nil
}

func parseRequested(_ params: Any?) throws -> [String] {
    let list = (params as? [String: Any])?["permissions"] as? [Any]
    guard let list = list else {
        throw AgentError("invalid_params", "`permissions` must be an array")
    }
    if list.isEmpty { throw AgentError("invalid_params", "`permissions` must not be empty") }
    var requested: [String] = []
    for item in list {
        guard let name = item as? String else {
            throw AgentError("invalid_params", "every permission name must be a string")
        }
        guard permissionNames.contains(name) else {
            throw AgentError("invalid_params", "unknown permission name")
        }
        if requested.contains(name) {
            throw AgentError("invalid_params", "a permission name appears twice")
        }
        requested.append(name)
    }
    if requested.contains("post_event") {
        throw AgentError("not_requestable", "post_event cannot be requested: input stays disabled")
    }
    return requested
}

/// One request line (without its newline) in, one response line out.
func handleLine(_ line: String, provider: PermissionProvider, testMode: Bool) -> String {
    if line.utf8.count > maxLineBytes {
        return errorLine(nil, AgentError("invalid_json", "request line is too long"))
    }
    if line.utf8.contains(10) || line.utf8.contains(13) {
        return errorLine(nil, AgentError("invalid_json", "a request must be exactly one line"))
    }
    guard let parsed = try? JSONSerialization.jsonObject(with: Data(line.utf8)),
        let object = parsed as? [String: Any], !hasDuplicateKeys(line)
    else {
        return errorLine(nil, AgentError("invalid_json", "not a JSON object with unique keys"))
    }
    guard let id = object["id"] as? String else {
        return errorLine(nil, AgentError("missing_field", "`id` must be a string"))
    }
    guard let version = isPlainInteger(object["version"]) else {
        return errorLine(id, AgentError("missing_field", "`version` must be a non-negative integer"))
    }
    guard let method = object["method"] as? String else {
        return errorLine(id, AgentError("missing_field", "`method` must be a string"))
    }
    if version != protocolVersion {
        return errorLine(
            id, AgentError("version_mismatch", "this service speaks protocol version \(protocolVersion)"))
    }
    switch method {
    case "describe":
        return okLine(
            id,
            [
                "app": "ReachAgent", "app_version": appVersion,
                "protocol_version": protocolVersion, "methods": methods, "test_mode": testMode,
            ])
    case "permissions":
        return okLine(id, provider.current())
    case "request_permissions":
        do {
            let names = try parseRequested(object["params"] ?? [String: Any]())
            let asked = provider.performsRequests ? names : []
            return okLine(id, ["requested": asked, "permissions": provider.request(asked)])
        } catch let error as AgentError {
            return errorLine(id, error)
        } catch {
            return errorLine(id, AgentError("invalid_params", "\(error)"))
        }
    default:
        return errorLine(id, AgentError("unknown_method", "unknown method `\(method)`"))
    }
}

// MARK: - Socket service

func peerAllowed(peerUid: uid_t, ownUid: uid_t) -> Bool { peerUid == ownUid }

func makeAddress(_ path: String) -> sockaddr_un {
    var address = sockaddr_un()
    address.sun_family = sa_family_t(AF_UNIX)
    address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
    let bytes = Array(path.utf8CString)
    withUnsafeMutableBytes(of: &address.sun_path) { destination in
        for (index, byte) in bytes.enumerated() where index < destination.count {
            destination[index] = UInt8(bitPattern: byte)
        }
    }
    return address
}

func bindAddress(_ fd: Int32, _ path: String, connect: Bool) -> Int32 {
    var address = makeAddress(path)
    let length = socklen_t(MemoryLayout<sockaddr_un>.size)
    return withUnsafePointer(to: &address) { pointer in
        pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { base in
            connect ? Foundation.connect(fd, base, length) : Foundation.bind(fd, base, length)
        }
    }
}

/// Create the listening socket. Refuses to replace anything that is not our own socket.
func makeListener(path: String) throws -> Int32 {
    guard path.hasPrefix("/"), path.utf8.count <= maxSocketPathBytes else {
        throw AgentError("invalid_path", "the socket path must be absolute and at most \(maxSocketPathBytes) bytes")
    }
    let parent = (path as NSString).deletingLastPathComponent
    var parentInfo = stat()
    guard stat(parent, &parentInfo) == 0, (parentInfo.st_mode & S_IFMT) == S_IFDIR,
        parentInfo.st_uid == getuid(), (parentInfo.st_mode & 0o022) == 0
    else {
        throw AgentError("invalid_path", "the socket directory must be ours and not writable by others")
    }
    var info = stat()
    if lstat(path, &info) == 0 {
        guard (info.st_mode & S_IFMT) == S_IFSOCK, info.st_uid == getuid() else {
            throw AgentError("path_not_socket", "the path exists and is not our socket; it was left alone")
        }
        unlink(path)
    }
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { throw AgentError("socket_failed", "socket() failed") }
    let oldMask = umask(0o077)
    let bound = bindAddress(fd, path, connect: false)
    umask(oldMask)
    guard bound == 0, chmod(path, 0o600) == 0, listen(fd, 8) == 0 else {
        close(fd)
        if bound == 0 { unlink(path) }
        throw AgentError("socket_failed", "bind, chmod or listen failed")
    }
    return fd
}

func writeAll(_ fd: Int32, _ data: Data) -> Bool {
    var offset = 0
    let bytes = [UInt8](data)
    while offset < bytes.count {
        let written = bytes.withUnsafeBytes { raw in
            write(fd, raw.baseAddress! + offset, bytes.count - offset)
        }
        if written <= 0 { return false }
        offset += written
    }
    return true
}

func handleConnection(_ fd: Int32, provider: PermissionProvider, testMode: Bool) {
    var timeout = timeval(tv_sec: 30, tv_usec: 0)
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
    var peerUid: uid_t = 0
    var peerGid: gid_t = 0
    guard getpeereid(fd, &peerUid, &peerGid) == 0, peerAllowed(peerUid: peerUid, ownUid: getuid()) else {
        let error = AgentError("peer_uid_mismatch", "the peer is not the user that runs the service")
        _ = writeAll(fd, Data((errorLine(nil, error) + "\n").utf8))
        return
    }
    var buffer = Data()
    var chunk = [UInt8](repeating: 0, count: 8192)
    while true {
        let count = read(fd, &chunk, chunk.count)
        if count <= 0 { return }
        buffer.append(contentsOf: chunk[0..<count])
        while let newline = buffer.firstIndex(of: 10) {
            let lineData = buffer[buffer.startIndex..<newline]
            if lineData.count > maxLineBytes {
                rejectTooLongLine(fd)
                return
            }
            buffer.removeSubrange(buffer.startIndex...newline)
            let reply: String
            if let line = String(data: lineData, encoding: .utf8) {
                reply = handleLine(line, provider: provider, testMode: testMode)
            } else {
                reply = errorLine(nil, AgentError("invalid_json", "the request is not UTF-8"))
            }
            if !writeAll(fd, Data((reply + "\n").utf8)) { return }
        }
        if buffer.count > maxLineBytes {
            rejectTooLongLine(fd)
            return
        }
    }
}

/// Answer an over-long request line with `invalid_json`; the caller then closes the connection.
/// The peer's remaining bytes are read (a bounded amount) first, so that closing with unread
/// data does not reset the connection before the peer has read the reply.
func rejectTooLongLine(_ fd: Int32) {
    let error = AgentError("invalid_json", "request line is too long")
    guard writeAll(fd, Data((errorLine(nil, error) + "\n").utf8)) else { return }
    shutdown(fd, SHUT_WR)
    var chunk = [UInt8](repeating: 0, count: 8192)
    for _ in 0..<16 where read(fd, &chunk, chunk.count) > 0 {}
}

/// Serve connections one after another. `maxConnections` stops the loop (self-test only).
func serve(listenFd: Int32, provider: PermissionProvider, testMode: Bool, maxConnections: Int?) {
    var handled = 0
    while maxConnections == nil || handled < maxConnections! {
        let fd = accept(listenFd, nil, nil)
        if fd < 0 {
            // Retry only the transient errors; anything else (a closed listener, no descriptors)
            // would spin forever.
            if errno == EINTR || errno == ECONNABORTED { continue }
            fputs("accept failed (errno \(errno)); the service stops\n", stderr)
            return
        }
        handleConnection(fd, provider: provider, testMode: testMode)
        close(fd)
        handled += 1
    }
}

// MARK: - Self-test

/// Send `lines`, read `expecting` replies; `peerClosed` (when given) tells whether the service
/// then closed the connection (end of stream) instead of waiting for more requests.
func clientExchange(
    path: String, lines: [Data], expecting: Int, peerClosed: ((Bool) -> Void)? = nil
) -> [[String: Any]]? {
    let fd = socket(AF_UNIX, SOCK_STREAM, 0)
    guard fd >= 0 else { return nil }
    defer { close(fd) }
    var timeout = timeval(tv_sec: 20, tv_usec: 0)
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
    guard bindAddress(fd, path, connect: true) == 0 else { return nil }
    for line in lines {
        var framed = line
        framed.append(10)
        guard writeAll(fd, framed) else { return nil }
    }
    var buffer = Data()
    var replies: [[String: Any]] = []
    var chunk = [UInt8](repeating: 0, count: 8192)
    while replies.count < expecting {
        let count = read(fd, &chunk, chunk.count)
        if count <= 0 { return nil }
        buffer.append(contentsOf: chunk[0..<count])
        while let newline = buffer.firstIndex(of: 10) {
            let lineData = buffer[buffer.startIndex..<newline]
            buffer.removeSubrange(buffer.startIndex...newline)
            guard let object = try? JSONSerialization.jsonObject(with: Data(lineData)),
                let reply = object as? [String: Any]
            else { return nil }
            replies.append(reply)
        }
    }
    if let peerClosed = peerClosed {
        peerClosed(read(fd, &chunk, chunk.count) == 0)
    }
    return replies
}

func selfTest() -> Never {
    var failures: [String] = []
    func check(_ condition: Bool, _ what: String) { if !condition { failures.append(what) } }
    func code(_ reply: [String: Any]) -> String? { (reply["error"] as? [String: Any])?["code"] as? String }
    func line(_ text: String) -> Data { Data(text.utf8) }

    var template = Array((NSTemporaryDirectory() + "reach-agent-XXXXXX").utf8CString)
    if template.count > maxSocketPathBytes - 10 { template = Array("/tmp/reach-agent-XXXXXX".utf8CString) }
    guard mkdtemp(&template) != nil else {
        fputs("self-test failed: cannot create a temporary directory\n", stderr)
        exit(1)
    }
    let directory = String(cString: template)
    let socketPath = directory + "/s"

    var info = stat()
    check(stat(directory, &info) == 0 && (info.st_mode & 0o777) == 0o700, "temporary directory mode is 0700")

    check(peerAllowed(peerUid: 501, ownUid: 501), "same uid is allowed")
    check(!peerAllowed(peerUid: 0, ownUid: 501), "other uid is refused")

    // An existing regular file must be refused and left alone.
    let plain = directory + "/plain.txt"
    FileManager.default.createFile(atPath: plain, contents: Data("keep".utf8))
    do {
        _ = try makeListener(path: plain)
        failures.append("makeListener accepted a regular file")
    } catch let error as AgentError {
        check(error.code == "path_not_socket", "regular file gives path_not_socket")
    } catch {
        failures.append("unexpected error for a regular file")
    }
    check(FileManager.default.fileExists(atPath: plain), "regular file still exists")
    unlink(plain)

    signal(SIGPIPE, SIG_IGN)
    guard let listener = try? makeListener(path: socketPath) else {
        fputs("self-test failed: cannot listen on the temporary socket\n", stderr)
        rmdir(directory)
        exit(1)
    }
    check(stat(socketPath, &info) == 0 && (info.st_mode & 0o777) == 0o600, "socket mode is 0600")

    let done = DispatchSemaphore(value: 0)
    Thread.detachNewThread {
        serve(listenFd: listener, provider: TestPermissionProvider(), testMode: true, maxConnections: 3)
        done.signal()
    }

    let first = clientExchange(
        path: socketPath,
        lines: [
            line(#"{"version":1,"id":"1","method":"describe"}"#),
            line(#"{"version":1,"id":"2","method":"permissions"}"#),
            line(#"{"version":1,"id":"3","method":"request_permissions","params":{"permissions":["accessibility"]}}"#),
            line(#"{"version":1,"id":"4","method":"request_permissions","params":{"permissions":["post_event"]}}"#),
            line(#"{"version":1,"id":"5","method":"request_permissions","params":{"permissions":[]}}"#),
        ], expecting: 5)
    if let r = first {
        let describe = r[0]["result"] as? [String: Any]
        check(r[0]["ok"] as? Bool == true && describe?["protocol_version"] as? Int == protocolVersion, "describe")
        check(describe?["test_mode"] as? Bool == true, "describe reports test mode")
        check(describe?["methods"] as? [String] == methods, "describe lists the methods")
        let perms = r[1]["result"] as? [String: String]
        check(perms == ["accessibility": "unknown", "screen_recording": "unknown", "post_event": "unknown"],
            "permissions are unknown in test mode")
        let requested = r[2]["result"] as? [String: Any]
        check((requested?["requested"] as? [String])?.isEmpty == true, "test mode requests nothing")
        check(requested?["permissions"] as? [String: String] == perms, "request keeps states unknown")
        check(code(r[3]) == "not_requestable", "post_event is not requestable")
        check(code(r[4]) == "invalid_params", "empty permission list is invalid")
    } else {
        failures.append("connection 1 failed")
    }

    let second = clientExchange(
        path: socketPath,
        lines: [
            line(#"{"version":2,"id":"a","method":"describe"}"#),
            line("not json"),
            line(#"{"version":1,"id":"c","method":"nope"}"#),
            line(#"{"version":1,"method":"describe"}"#),
            line(#"{"version":1,"version":1,"id":"e","method":"describe"}"#),
        ], expecting: 5)
    if let r = second {
        check(code(r[0]) == "version_mismatch", "version mismatch")
        check(code(r[1]) == "invalid_json", "not json")
        check(code(r[2]) == "unknown_method", "unknown method")
        check(code(r[3]) == "missing_field", "missing id")
        check(code(r[4]) == "invalid_json", "duplicate key")
    } else {
        failures.append("connection 2 failed")
    }

    var thirdClosed = false
    let third = clientExchange(
        path: socketPath, lines: [Data(repeating: 0x78, count: maxLineBytes + 1)], expecting: 1,
        peerClosed: { thirdClosed = $0 })
    check(third.map { code($0[0]) } == "invalid_json", "over-long line")
    check(thirdClosed, "over-long line closes the connection")

    check(done.wait(timeout: .now() + 10) == .success, "service stopped after three connections")
    close(listener)
    unlink(socketPath)
    // `exit` does not run `defer`, so the directory is removed explicitly.
    check(rmdir(directory) == 0, "temporary directory removed")

    if failures.isEmpty {
        print("ReachAgent self-test passed; no screen capture, no permission prompt, no input")
        exit(0)
    }
    for failure in failures { fputs("self-test failed: \(failure)\n", stderr) }
    exit(1)
}

// MARK: - Entry point

func usage() -> Never {
    fputs("usage: ReachAgent --self-test | --serve --socket <absolute path> [--test-mode]\n", stderr)
    exit(2)
}

@main
struct ReachAgent {
    static func main() {
        let args = Array(CommandLine.arguments.dropFirst())
        if args == ["--self-test"] { selfTest() }
        guard args.first == "--serve", args.count >= 3, args[1] == "--socket" else { usage() }
        let path = args[2]
        let rest = Array(args.dropFirst(3))
        guard rest.isEmpty || rest == ["--test-mode"] else { usage() }
        let testMode = rest == ["--test-mode"]
        signal(SIGPIPE, SIG_IGN)
        do {
            let listener = try makeListener(path: path)
            let provider: PermissionProvider = testMode ? TestPermissionProvider() : SystemPermissionProvider()
            serve(listenFd: listener, provider: provider, testMode: testMode, maxConnections: nil)
        } catch let error as AgentError {
            fputs("ReachAgent: \(error.code): \(error.message)\n", stderr)
            exit(2)
        } catch {
            fputs("ReachAgent: \(error)\n", stderr)
            exit(2)
        }
    }
}
