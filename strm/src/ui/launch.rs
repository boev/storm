use crate::core::version::Freshness;
use crate::core::yaml::{self, Value};
use std::fmt::Write as _;

const ART: &str = include_str!("../../../controller/lib/banner.txt");
const THEME: &str = include_str!("../../../controller/themes/dusk.json");

pub(crate) fn logo(truecolor: bool) -> String {
    let mut output = String::new();
    if let Some(theme) = theme() {
        let line_count = ART.lines().count();
        let max_width = ART
            .lines()
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(1);
        let last_y = line_count.saturating_sub(1).max(1);
        for (y, line) in ART.lines().enumerate() {
            output.push_str("  ");
            for (x, ch) in line.chars().enumerate() {
                if ch == ' ' {
                    output.push(ch);
                    continue;
                }
                let t = (x as f64 / max_width.saturating_sub(1).max(1) as f64) * 0.85
                    + (y as f64 / last_y as f64) * 0.15;
                let mut rgb = interpolate(&theme.gradient, t);
                if "╔╗╚╝═║".contains(ch) {
                    rgb = rgb.map(|channel| round_even(f64::from(channel) * 0.55));
                }
                paint(&mut output, ch, rgb, truecolor, false);
            }
            output.push('\n');
        }
        output.push('\n');
    }
    output
}

fn omp_detail(selected: Option<&str>, tested: &str) -> String {
    match selected {
        Some(version) if version == tested => String::new(),
        Some(version)
            if crate::core::release::version_cmp(version, tested).is_some_and(|o| o.is_gt()) =>
        {
            format!(" · tested {tested}")
        }
        _ => format!(" · tested {tested} · run `update`"),
    }
}

pub(crate) fn omp_status(selected: Option<&str>, tested: &str) -> String {
    format!(
        "OMP {}{}",
        selected.unwrap_or("unavailable"),
        omp_detail(selected, tested)
    )
}

fn model_label(selector: &str) -> String {
    let (model, level) = crate::core::launch_config::split_effort(selector);
    format!(
        "{} · reasoning {}",
        clean(model),
        level.unwrap_or("OMP default")
    )
}

pub(crate) fn session_row(
    title: &str,
    root: &std::path::Path,
    current: &std::path::Path,
    home: &std::path::Path,
    modified: std::time::SystemTime,
    model: Option<&str>,
) -> String {
    let age = match modified.elapsed().map(|duration| duration.as_secs()) {
        Err(_) => "clock skew".to_owned(),
        Ok(0..60) => "now".to_owned(),
        Ok(s @ 60..3600) => format!("{}m ago", s / 60),
        Ok(s @ 3600..86400) => format!("{}h ago", s / 3600),
        Ok(s) => format!("{}d ago", s / 86400),
    };
    let folder = root.strip_prefix(home).map_or_else(
        |_| root.display().to_string(),
        |path| format!("~/{}", path.display()),
    );
    let here = if root == current { " · here" } else { "" };
    let title = if title.is_empty() {
        "(untitled)"
    } else {
        title
    };
    let model = model.map_or_else(|| "unknown".into(), model_label);
    format!("{age} · {title} · {folder}{here} · model {model}")
}

pub(crate) fn versions(
    model: Option<&str>,
    tools: Option<[Option<&str>; 3]>,
    tested_omp: Option<&str>,
    freshness: Option<Freshness>,
    color: bool,
    truecolor: bool,
) -> String {
    let version = clean(&crate::core::version::current_version());
    let Some([omp, rtk, gitleaks]) = tools else {
        return format!("◆ {version}\n{}\n", clean(model.unwrap_or_default()));
    };
    let (mark, detail) = match freshness {
        Some(Freshness::ReleaseCurrent) => ("✔", " · Up to date"),
        Some(Freshness::DevCurrent) if tested_omp != omp => ("○", " · Source matches local main"),
        Some(Freshness::DevCurrent) => ("✔", " · Up to date · local main"),
        Some(Freshness::DevDifferent) => ("○", " · Differs from local main · rebuild from main"),
        Some(Freshness::DevUnverified) => ("○", " · Not verified against local main"),
        None => ("◆", ""),
    };
    let palette = color.then(theme).flatten();
    let mut output = String::new();
    if let Some(theme) = &palette {
        let rgb = match freshness {
            Some(_) if mark == "✔" => theme.done,
            Some(_) => theme.secondary,
            None => theme.text,
        };
        paint(
            &mut output,
            format_args!("  {mark} {version}"),
            rgb,
            truecolor,
            true,
        );
        if !detail.is_empty() {
            paint(&mut output, detail, rgb, truecolor, false);
        }
    } else {
        let _ = write!(output, "  {mark} {version}{detail}");
    }
    output.push('\n');
    for (name, value, missing) in [
        ("OMP", omp, "unavailable"),
        ("RTK", rtk, "unavailable"),
        ("Gitleaks", gitleaks, "unavailable"),
        ("Model", model, "not configured"),
    ] {
        let target = tested_omp.filter(|pin| name == "OMP" && value != Some(*pin));
        let checked = name != "Model" && value.is_some() && target.is_none();
        let mark = if name == "Model" {
            "·"
        } else if checked {
            "✔"
        } else {
            "○"
        };
        let label = format!("  {mark} {name:<8}  ");
        if let Some(theme) = &palette {
            let rgb = if checked { theme.done } else { theme.secondary };
            paint(&mut output, label, rgb, truecolor, false);
        } else {
            output.push_str(&label);
        }
        if name == "Model" {
            output.push_str(&value.map_or_else(|| "OMP · /login · /model".into(), model_label));
        } else {
            output.push_str(&clean(value.unwrap_or(missing)));
        }
        if let Some(tested) = target {
            output.push_str(&omp_detail(value, tested));
        }
        output.push('\n');
    }
    output.push('\n');
    output
}

pub(crate) const DEV_UPDATE: &str = concat!(
    "Storm: manual rebuild from checkout · STRM_INSTALL_DIR=<install-dir> ./install.sh --dev\n",
    "Dev tools: strm update\n",
    "Running chats: exit → strm ai → Resume previous sessions",
);

pub(crate) fn status_text(status: Freshness, engine_matches: bool) -> &'static str {
    match status {
        Freshness::ReleaseCurrent => "Storm up to date",
        Freshness::DevCurrent if !engine_matches => "Storm source matches local main",
        Freshness::DevCurrent => "Storm up to date · local main",
        Freshness::DevDifferent => "Dev build differs from local main · rebuild from main",
        Freshness::DevUnverified => "Dev build · not verified against local main",
    }
}

pub(crate) fn menu(sections: &[(&str, Vec<String>)]) -> String {
    let mut output = String::new();
    let mut index = 1usize;
    for (heading, choices) in sections {
        let heading = clean(heading);
        if !heading.is_empty() {
            let _ = writeln!(output, "{heading}");
        }
        for choice in choices {
            let choice = clean(choice);
            let _ = writeln!(output, "  {index}. {choice}");
            index += 1;
        }
    }
    output
}

pub(super) fn clean(value: &str) -> String {
    value
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

pub(super) struct Theme {
    gradient: Vec<[u8; 3]>,
    pub(super) pulse: [u8; 3],
    pub(super) back: [u8; 3],
    pub(super) text: [u8; 3],
    pub(super) done: [u8; 3],
    pub(super) attention: [u8; 3],
    pub(super) error: [u8; 3],
    pub(super) secondary: [u8; 3],
}

pub(super) fn theme() -> Option<Theme> {
    let Value::Mapping(root) = yaml::parse(THEME).ok()? else {
        return None;
    };
    let Value::Mapping(colors) = root.get("colors")? else {
        return None;
    };
    let color = |name: &str| match colors.get(name)? {
        Value::String(hex) => parse_hex(hex),
        _ => None,
    };
    let Value::Sequence(stops) = root.get("gradient")? else {
        return None;
    };
    let gradient = stops
        .iter()
        .map(|stop| match stop {
            Value::String(stop) => color(stop).or_else(|| parse_hex(stop)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Theme {
        gradient,
        pulse: color("pulse")?,
        back: color("back")?,
        text: color("text")?,
        done: color("done")?,
        attention: color("attention")?,
        error: color("error")?,
        secondary: color("secondary")?,
    })
}

fn parse_hex(value: &str) -> Option<[u8; 3]> {
    let value = value.strip_prefix('#')?;
    if value.len() != 6 {
        return None;
    }
    Some([
        u8::from_str_radix(value.get(0..2)?, 16).ok()?,
        u8::from_str_radix(value.get(2..4)?, 16).ok()?,
        u8::from_str_radix(value.get(4..6)?, 16).ok()?,
    ])
}

pub(super) fn interpolate(stops: &[[u8; 3]], t: f64) -> [u8; 3] {
    if stops.is_empty() {
        return [0; 3];
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let position = t.clamp(0.0, 1.0) * (stops.len() - 1) as f64;
    let index = (position.floor() as usize).min(stops.len() - 2);
    let fraction = position - index as f64;
    std::array::from_fn(|channel| {
        round_even(
            f64::from(stops[index][channel])
                + (f64::from(stops[index + 1][channel]) - f64::from(stops[index][channel]))
                    * fraction,
        )
    })
}

fn round_even(value: f64) -> u8 {
    value.round_ties_even().clamp(0.0, 255.0) as u8
}

pub(super) fn paint(
    output: &mut String,
    text: impl std::fmt::Display,
    rgb: [u8; 3],
    truecolor: bool,
    bold: bool,
) {
    if truecolor {
        let _ = write!(
            output,
            "\x1b[{}38;2;{};{};{}m{text}\x1b[0m",
            if bold { "1;" } else { "" },
            rgb[0],
            rgb[1],
            rgb[2]
        );
    } else {
        let [red, green, blue] = rgb.map(|value| round_even(f64::from(value) / 255.0 * 5.0));
        let _ = write!(
            output,
            "\x1b[{}38;5;{}m{text}\x1b[0m",
            if bold { "1;" } else { "" },
            16 + 36 * red + 6 * green + blue
        );
    }
}
