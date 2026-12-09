use std::fmt::Write;
use std::time::Duration;

use laravel::http::HeaderValue;

/// One metric of the header: a name, with a duration, a description, or both.
#[derive(Debug, Clone)]
pub(crate) struct Metric {
    pub(crate) name: String,
    pub(crate) duration: Option<Duration>,
    pub(crate) description: Option<String>,
}

/// The `Server-Timing` header: the first `max_metrics` of `metrics` that fit in `max_length`
/// bytes, then `total`, which is always sent. `None` when not even `total` fits.
pub(crate) fn header(
    metrics: &[Metric],
    total: Duration,
    max_metrics: usize,
    max_length: usize,
) -> Option<HeaderValue> {
    let total = entry(&Metric {
        name: "total".to_owned(),
        duration: Some(total),
        description: None,
    });
    let mut header = String::new();
    for metric in metrics.iter().take(max_metrics) {
        let entry = entry(metric);
        if header.len() + entry.len() + ", ".len() + total.len() > max_length {
            break;
        }
        header.push_str(&entry);
        header.push_str(", ");
    }
    header.push_str(&total);

    // Only visible ASCII is written, which a header value always takes.
    (header.len() <= max_length)
        .then(|| HeaderValue::from_str(&header).ok())
        .flatten()
}

/// A metric as the header writes it, such as `db;dur=12.3;desc="4 queries"`.
fn entry(metric: &Metric) -> String {
    let mut entry = token(&metric.name);
    // Devtools show the description in place of the name, so a name that had to change keeps
    // its own words there.
    let description = metric
        .description
        .as_deref()
        .or_else(|| (entry != metric.name).then_some(metric.name.as_str()))
        .filter(|description| !description.is_empty());
    if let Some(duration) = metric.duration {
        let _ = write!(entry, ";dur={:.1}", duration.as_secs_f64() * 1000.0);
    }
    if let Some(description) = description {
        entry.push_str(";desc=");
        quote(&mut entry, description);
    }

    entry
}

/// A name as a header token: each character a token can't hold becomes `_`.
fn token(name: &str) -> String {
    if name.is_empty() {
        return "metric".to_owned();
    }

    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// A description as a quoted string: `"` and `\` are escaped, and each character that isn't
/// printable ASCII, such as a line break or an accent, becomes `?`.
fn quote(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            ' '..='~' => out.push(c),
            _ => out.push('?'),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metric(name: &str, ms: Option<f64>, description: Option<&str>) -> Metric {
        Metric {
            name: name.to_owned(),
            duration: ms.map(|ms| Duration::from_secs_f64(ms / 1000.0)),
            description: description.map(str::to_owned),
        }
    }

    fn render(metrics: &[Metric], max_metrics: usize, max_length: usize) -> Option<String> {
        header(
            metrics,
            Duration::from_micros(140_200),
            max_metrics,
            max_length,
        )
        .map(|value| value.to_str().unwrap().to_owned())
    }

    #[test]
    fn metrics_have_a_duration_a_description_or_both_and_total_comes_last() {
        let metrics = [
            metric("db", Some(12.34), Some("4 queries")),
            metric("cache", Some(1.06), None),
            metric("region", None, Some("eu-west-1")),
        ];

        assert_eq!(
            render(&metrics, 20, 2048).unwrap(),
            r#"db;dur=12.3;desc="4 queries", cache;dur=1.1, region;desc="eu-west-1", total;dur=140.2"#
        );
        assert_eq!(render(&[], 20, 2048).unwrap(), "total;dur=140.2");
    }

    #[test]
    fn names_become_tokens_and_keep_their_words_in_the_description() {
        let metrics = [
            metric("render view", Some(1.0), None),
            metric("a,b;c=d", Some(1.0), Some("given")),
            metric("", Some(1.0), None),
            metric("ok-name_1.2", None, None),
        ];

        assert_eq!(
            render(&metrics, 20, 2048).unwrap(),
            r#"render_view;dur=1.0;desc="render view", a_b_c_d;dur=1.0;desc="given", metric;dur=1.0, ok-name_1.2, total;dur=140.2"#
        );
    }

    #[test]
    fn descriptions_are_escaped_and_never_break_the_header() {
        let metrics = [
            metric("quote", None, Some(r#"say "hi" \ bye"#)),
            metric("injected", None, Some("x\r\nSet-Cookie: a=b")),
            metric("café", None, None),
        ];

        let header = render(&metrics, 20, 2048).unwrap();
        assert_eq!(
            header,
            r#"quote;desc="say \"hi\" \\ bye", injected;desc="x??Set-Cookie: a=b", caf_;desc="caf?", total;dur=140.2"#
        );
    }

    #[test]
    fn the_caps_drop_metrics_from_the_end_but_keep_total() {
        let metrics: Vec<_> = (0..50)
            .map(|i| metric(&format!("step{i}"), Some(1.0), Some("a long description")))
            .collect();

        assert_eq!(
            render(&metrics, 2, 2048).unwrap(),
            r#"step0;dur=1.0;desc="a long description", step1;dur=1.0;desc="a long description", total;dur=140.2"#
        );
        assert_eq!(render(&metrics, 0, 2048).unwrap(), "total;dur=140.2");

        for max_length in [15, 60, 100, 500] {
            let header = render(&metrics, 50, max_length).unwrap();
            assert!(header.len() <= max_length, "{header}");
            assert!(header.ends_with("total;dur=140.2"), "{header}");
        }
        assert_eq!(render(&metrics, 50, 14), None);
    }
}
