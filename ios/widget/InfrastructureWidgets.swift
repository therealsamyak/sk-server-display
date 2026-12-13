import SwiftUI
import WidgetKit

struct InfrastructurePanel {
    struct Metric: Identifiable {
        let label: String
        let value: String
        var id: String { label }

        init(_ label: String, _ value: String) {
            self.label = label
            self.value = value
        }
    }

    let kind: String
    let title: String
    let symbol: String
    let headline: Metric
    let details: [Metric]

    static let overview = Self(
        kind: "InfrastructureOverviewDemo", title: "Infrastructure Overview", symbol: "server.rack",
        headline: Metric("Hosts online", "5 / 6"),
        details: [containers.headline, Metric("Agent tokens today", agents.headline.value), services.headline]
    )
    static let containers = Self(
        kind: "ContainerStatusDemo", title: "Containers", symbol: "shippingbox",
        headline: Metric("Containers running", "18 / 20"),
        details: [Metric("Restarting", "1"), Metric("Stopped", "1"), Metric("CPU load", "34%")]
    )
    static let agents = Self(
        kind: "CodingAgentUsageDemo", title: "Coding Agent Usage", symbol: "terminal",
        headline: Metric("Tokens today", "1.84M"),
        details: [
            Metric("Last 7 days", "8.72M"), Metric("Codex today", "1.22M"),
            Metric("Claude today", "620K"), Metric("Cached", "68%")
        ]
    )
    static let services = Self(
        kind: "ServiceHealthDemo", title: "Service Health", symbol: "checkmark.shield",
        headline: Metric("Services healthy", "8 / 9"),
        details: [
            Metric("Public endpoints", "3 / 3"), Metric("Internal services", "5 / 5"),
            Metric("Scheduled backups", "Degraded")
        ]
    )
    static let fleet = Self(
        kind: "FleetAndDisksDemo", title: "Fleet & Disks", symbol: "internaldrive",
        headline: Metric("Storage used", "62%"),
        details: [
            Metric("Capacity used", "1.24 / 2.00 TB"), Metric("CPU load", "42%"),
            Metric("RAM used", "61%"), Metric("Disks healthy", "3 / 4")
        ]
    )
}

private struct DemoEntry: TimelineEntry {
    let date = Date.now
}

private struct DemoProvider: TimelineProvider {
    func placeholder(in context: Context) -> DemoEntry { DemoEntry() }

    func getSnapshot(in context: Context, completion: @escaping (DemoEntry) -> Void) {
        completion(DemoEntry())
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<DemoEntry>) -> Void) {
        completion(Timeline(entries: [DemoEntry()], policy: .never))
    }
}

struct InfrastructureWidget: Widget {
    let panel: InfrastructurePanel

    var body: some WidgetConfiguration {
        StaticConfiguration(kind: panel.kind, provider: DemoProvider()) { _ in
            InfrastructureWidgetView(panel: panel)
        }
        .configurationDisplayName("\(panel.title) Demo")
        .description("Preview infrastructure status with sample data.")
        .supportedFamilies([.systemMedium])
    }
}

private struct InfrastructureWidgetView: View {
    let panel: InfrastructurePanel

    var body: some View {
        if #available(iOS 17.0, *) {
            content.containerBackground(.fill.tertiary, for: .widget)
        } else {
            content.padding(16).background(.background)
        }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: panel.symbol)
                    .foregroundStyle(.tint)
                    .accessibilityHidden(true)
                Text(panel.title)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
                Spacer(minLength: 4)
                Text("Demo")
                    .font(.caption2.weight(.semibold))
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(.quaternary, in: Capsule())
                    .fixedSize()
            }

            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(panel.headline.value)
                        .font(.system(.title, design: .monospaced).weight(.semibold))
                        .foregroundStyle(.tint)
                        .minimumScaleFactor(0.6)
                    Text(panel.headline.label)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .minimumScaleFactor(0.8)
                }
                .lineLimit(1)
                .frame(maxWidth: 105, alignment: .leading)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(panel.headline.label)
                .accessibilityValue(panel.headline.value)

                VStack(spacing: 4) {
                    ForEach(panel.details) { metric in
                        HStack(spacing: 6) {
                            Text(metric.label).foregroundStyle(.secondary)
                            Spacer(minLength: 0)
                            Text(metric.value).monospacedDigit().fixedSize(horizontal: true, vertical: false)
                        }
                        .font(.caption2)
                        .lineLimit(1)
                        .minimumScaleFactor(0.75)
                        .accessibilityElement(children: .combine)
                    }
                }
                .padding(.leading, 12)
                .overlay(alignment: .leading) {
                    Rectangle().fill(.quaternary).frame(width: 1)
                        .accessibilityHidden(true)
                }
            }
            .frame(maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
