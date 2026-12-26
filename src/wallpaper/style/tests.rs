use super::*;

#[test]
fn style_names_round_trip_through_text() {
    for name in ALL_STATUS_STYLES {
        assert_eq!(
            StatusStyleName::status_style_from_text(name.style_name_text()),
            Some(name)
        );
    }
    assert_eq!(StatusStyleName::CyreneBow.style_name_text(), "cyrene-bow");
    assert_eq!(
        StatusStyleName::YolandaKokomi.style_name_text(),
        "yolanda-kokomi"
    );
}

#[test]
fn presets_reserve_the_top_right_for_the_toolbar() {
    for name in ALL_STATUS_STYLES {
        let StyleArrangement::Sides { left, right } = status_style_by_name(name).arrangement else {
            panic!("{name:?} needs a corner layout");
        };
        assert!(left.width > 0. && right.width > 0., "{name:?}");
        assert!(
            left.clock.is_some_and(|clock| clock != left.panels),
            "{name:?}"
        );
        assert_eq!(right.clock, None, "{name:?}");
        assert_eq!(right.panels, StyleAnchor::Bottom, "{name:?}");
        assert_eq!(left.groups.len(), 1, "{name:?}");
        assert_eq!(right.groups.len(), 1, "{name:?}");
        let areas = [left, right];
        for group in [PanelGroup::Hosts, PanelGroup::Others] {
            let count = areas
                .iter()
                .flat_map(|area| area.groups)
                .filter(|placed| **placed == group)
                .count();
            assert_eq!(count, 1, "{name:?} places {group:?} {count} times");
        }
        assert!(
            left.width + right.width <= 0.6,
            "{name:?} covers the middle"
        );
    }
}

#[test]
fn parses_style_names_in_kebab_case() {
    #[derive(Deserialize)]
    struct Holder {
        style: StatusStyleName,
    }
    let holder: Holder = toml::from_str("style = \"yolanda-evernight\"").expect("style parses");
    assert_eq!(holder.style, StatusStyleName::YolandaEvernight);
    assert!(toml::from_str::<Holder>("style = \"unknown\"").is_err());
}

#[test]
fn blended_palettes_start_and_end_at_their_wallpapers() {
    let tone = |red_green_blue, opacity| StyleTone(red_green_blue, opacity);
    let middle = tone(0x000000, 0.0).blend(tone(0xff8040, 1.0), 0.5);
    assert_eq!((middle.0, middle.1), (0x804020, 0.5));

    let [from, to] =
        [ALL_STATUS_STYLES[0], ALL_STATUS_STYLES[1]].map(|name| status_style_by_name(name).palette);
    assert_eq!(from.blend(to, 0.).text.0, from.text.0);
    assert_eq!(from.blend(to, 1.).panel.0, to.panel.0);
    assert_eq!(from.blend(to, 7.).text.0, to.text.0);
}
