import SwiftUI
import WidgetKit

private struct StatusEntry: TimelineEntry {
    let date: Date
    let reading: StatusReading

    static func sample() -> StatusEntry {
        StatusEntry(date: .now, reading: status_display_read_metrics())
    }

    // No live probe. Battery -1 and zero totals draw as dashes.
    static func unavailable() -> StatusEntry {
        StatusEntry(date: .now, reading: StatusReading(
            memory_available: 0, memory_total: 0, disk_available: 0, disk_total: 0,
            offset: 0, battery: -1, charging: 0))
    }
}

private struct StatusProvider: TimelineProvider {
    func placeholder(in context: Context) -> StatusEntry {
        .unavailable()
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

            let reading = entry.reading
            metric("Battery", reading.battery >= 0 ? "\(reading.battery)%" : "–")
            metric("Memory", usedPercent(available: reading.memory_available, total: reading.memory_total))
            metric("Storage", usedPercent(available: reading.disk_available, total: reading.disk_total))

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

}

private struct DeviceStatusWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "DeviceStatus", provider: StatusProvider()) { entry in
            StatusWidgetView(entry: entry)
        }
        .configurationDisplayName("Device Status")
        .description("Shows this device’s battery, memory, and storage.")
        .supportedFamilies([.systemSmall])
    }
}

@main
struct StatusDisplayWidgetBundle: WidgetBundle {
    var body: some Widget {
        DeviceStatusWidget()
        InfrastructureWidget(panel: .overview)
        InfrastructureWidget(panel: .containers)
        InfrastructureWidget(panel: .agents)
        InfrastructureWidget(panel: .services)
        InfrastructureWidget(panel: .fleet)
    }
}
