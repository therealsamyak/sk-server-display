import SwiftUI
import WidgetKit

private struct StatusEntry: TimelineEntry {
    let date: Date
    let reading: StatusReading?

    static func sample() -> StatusEntry {
        var reading = StatusReading()
        status_display_read_metrics(&reading)
        return StatusEntry(date: .now, reading: reading)
    }
}

private struct StatusProvider: TimelineProvider {
    func placeholder(in context: Context) -> StatusEntry {
        StatusEntry(date: .now, reading: nil)
    }

    func getSnapshot(in context: Context, completion: @escaping (StatusEntry) -> Void) {
        if context.isPreview {
            completion(placeholder(in: context))
            return
        }
        DispatchQueue.main.async {
            completion(StatusEntry.sample())
        }
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<StatusEntry>) -> Void) {
        DispatchQueue.main.async {
            let entry = StatusEntry.sample()
            let next = entry.date.addingTimeInterval(30 * 60)
            completion(Timeline(entries: [entry], policy: .after(next)))
        }
    }
}

private struct StatusWidgetView: View {
    let entry: StatusEntry

    var body: some View {
        if #available(iOS 17.0, *) {
            content.containerBackground(.fill.tertiary, for: .widget)
        } else {
            content.padding(12).background(.background)
        }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("Device status")
                .font(.headline)
                .lineLimit(1)

            if let reading = entry.reading {
                metric("Battery", reading.battery >= 0 ? "\(reading.battery)%" : "–")
                metric("Memory", usedPercent(available: reading.memory_available, total: reading.memory_total))
                metric("Storage", usedPercent(available: reading.disk_available, total: reading.disk_total))
                metric("Uptime", uptime(reading.uptime))
            } else {
                metric("Battery", "–")
                metric("Memory", "–")
                metric("Storage", "–")
                metric("Uptime", "–")
            }

            Spacer(minLength: 0)
            HStack(spacing: 3) {
                Text("Sample age")
                Text(entry.date, style: .relative)
            }
            .font(.caption2)
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .accessibilityElement(children: .combine)
        }
    }

    private func metric(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label)
            Spacer(minLength: 3)
            Text(value).monospacedDigit()
        }
        .lineLimit(1)
        .font(.caption)
        .accessibilityElement(children: .combine)
    }

    private func usedPercent(available: Int64, total: Int64) -> String {
        guard total > 0 else { return "–" }
        let used = total - min(max(0, available), total)
        return "\(Int((100 * Double(used) / Double(total)).rounded()))%"
    }

    private func uptime(_ seconds: UInt64) -> String {
        let hours = seconds / 3_600
        if hours >= 24 {
            return "\(hours / 24)d \(hours % 24)h"
        }
        if hours > 0 {
            return "\(hours)h \(seconds / 60 % 60)m"
        }
        return "\(seconds / 60)m"
    }
}

@main
struct StatusDisplayWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "DeviceStatus", provider: StatusProvider()) { entry in
            StatusWidgetView(entry: entry)
        }
        .configurationDisplayName("Device Status")
        .description("Shows this device’s battery, memory, storage, and uptime.")
        .supportedFamilies([.systemSmall])
    }
}
