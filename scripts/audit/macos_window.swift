import ApplicationServices
import Foundation

guard CommandLine.arguments.count == 2 || CommandLine.arguments.count == 3,
      let pid = Int32(CommandLine.arguments[1]) else {
    fputs("用法：macos_window <pid> [测试文本]\n", stderr)
    exit(2)
}

let windows = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID)
    as? [[String: Any]] ?? []
let window = windows.first { item in
    item[kCGWindowOwnerPID as String] as? Int32 == pid
        && item[kCGWindowLayer as String] as? Int == 0
}
var result: [String: Any] = [
    "window_id": window?[kCGWindowNumber as String] ?? NSNull(),
    "window_bounds": window?[kCGWindowBounds as String] ?? NSNull(),
    "screen_recording_allowed": CGPreflightScreenCaptureAccess(),
    "accessibility_allowed": AXIsProcessTrusted(),
]

func attribute(_ element: AXUIElement, _ name: String) -> (AXError, CFTypeRef?) {
    var value: CFTypeRef?
    let status = AXUIElementCopyAttributeValue(element, name as CFString, &value)
    return (status, value)
}

if CommandLine.arguments.count == 3, AXIsProcessTrusted(), window != nil {
    let app = AXUIElementCreateApplication(pid)
    AXUIElementSetMessagingTimeout(app, 0.2)
    let (status, windowValues) = attribute(app, kAXWindowsAttribute)
    var remaining = windowValues as? [AXUIElement] ?? []
    let needle = CommandLine.arguments[2]
    var textHits: [String] = []
    var roles: [String: Int] = [:]
    var nodeCount = 0
    let deadline = ProcessInfo.processInfo.systemUptime + 2
    while !remaining.isEmpty, nodeCount < 300, ProcessInfo.processInfo.systemUptime < deadline {
        let element = remaining.removeLast()
        nodeCount += 1
        let role = attribute(element, kAXRoleAttribute).1 as? String ?? "未知"
        roles[role, default: 0] += 1
        for name in [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute] {
            if let string = attribute(element, name).1 as? String, string.contains(needle) {
                textHits.append("\(role).\(name)")
            }
        }
        if let children = attribute(element, kAXChildrenAttribute).1 as? [AXUIElement] {
            remaining.append(contentsOf: children)
        }
    }
    result["ax_windows_status"] = status.rawValue
    result["ax_nodes"] = nodeCount
    result["ax_roles"] = roles
    result["ax_text_hits"] = textHits
    result["ax_truncated"] = !remaining.isEmpty
}

let json = try JSONSerialization.data(withJSONObject: result, options: [.sortedKeys])
FileHandle.standardOutput.write(json)
FileHandle.standardOutput.write(Data([10]))
