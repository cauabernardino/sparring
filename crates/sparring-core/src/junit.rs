//! JUnit XML for a report. One writer shared by the CLI, Rust and Python, so the
//! same run always produces the same XML.
//!
//! Mapping: a test suite per connection, a test case per assertion (plus any
//! other action that failed), and a failing `connected` case for connections
//! that never arrived or weren't expected.

use std::time::Duration;

use crate::report::{ActionResult, Report, ScenarioFailure, Status};

struct Suite {
    name: String,
    cases: Vec<Case>,
    system_out: Vec<String>,
    time: Duration,
}

struct Case {
    name: String,
    time: Duration,
    outcome: CaseOutcome,
}

enum CaseOutcome {
    Passed,
    Failed { kind: String, text: String },
    Error { kind: String, text: String },
    Skipped { message: String },
}

pub(crate) fn render(report: &Report) -> String {
    let suites = suites(report);
    let total = Counts::of(suites.iter().flat_map(|s| &s.cases));

    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<testsuites name=\"sparring\" {} time=\"{}\">\n",
        total.attributes(),
        seconds(report.duration)
    ));
    for suite in &suites {
        write_suite(&mut xml, suite);
    }
    xml.push_str("</testsuites>\n");
    xml
}

fn suites(report: &Report) -> Vec<Suite> {
    let mut suites = Vec::new();
    for scenario in &report.scenarios {
        let first = suites.len();

        for number in 1..=scenario.expected_connections {
            let name = scenario.suite_name(number);
            match scenario.connections.iter().find(|c| c.number == number) {
                Some(connection) => suites.push(Suite {
                    name,
                    cases: connection
                        .actions
                        .iter()
                        .filter(|a| {
                            a.kind.is_assertion()
                                || matches!(a.status, Status::Failed | Status::Error)
                        })
                        .map(case)
                        .collect(),
                    system_out: connection
                        .warnings
                        .iter()
                        .map(ToString::to_string)
                        .chain(connection.session.iter().map(ToString::to_string))
                        .collect(),
                    time: connection.actions.iter().map(|a| a.duration).sum(),
                }),
                None => {
                    let failure = ScenarioFailure::NeverConnected {
                        connection: number,
                        of: scenario.expected_connections,
                    };
                    suites.push(connection_failure(name, &failure));
                }
            }
        }
        for failure in &scenario.failures {
            if let ScenarioFailure::UnexpectedConnection { number, .. } = failure {
                let name = format!("{} (unexpected connection {number})", scenario.name);
                suites.push(connection_failure(name, failure));
            }
        }

        if let Some(suite) = suites.get_mut(first) {
            let load_warnings = scenario.warnings.iter().map(ToString::to_string);
            suite.system_out.splice(0..0, load_warnings);
        }
    }
    suites
}

fn case(action: &ActionResult) -> Case {
    let detail = action.detail.as_ref();
    let kind = detail
        .map(|d| d.kind.as_str().to_owned())
        .unwrap_or_default();
    let text = detail.map(|d| d.text.clone()).unwrap_or_default();
    Case {
        name: action.label(),
        time: action.duration,
        outcome: match action.status {
            Status::Passed => CaseOutcome::Passed,
            Status::Failed => CaseOutcome::Failed { kind, text },
            Status::Error => CaseOutcome::Error { kind, text },
            Status::Skipped => CaseOutcome::Skipped { message: text },
        },
    }
}

fn connection_failure(name: String, failure: &ScenarioFailure) -> Suite {
    let kind = match failure {
        ScenarioFailure::NeverConnected { .. } => "never_connected",
        ScenarioFailure::UnexpectedConnection { .. } => "unexpected_connection",
    };
    Suite {
        name,
        cases: vec![Case {
            name: "connected".to_owned(),
            time: Duration::ZERO,
            outcome: CaseOutcome::Failed {
                kind: kind.to_owned(),
                text: failure.to_string(),
            },
        }],
        system_out: Vec::new(),
        time: Duration::ZERO,
    }
}

#[derive(Default)]
struct Counts {
    tests: usize,
    failures: usize,
    errors: usize,
    skipped: usize,
}

impl Counts {
    fn of<'a>(cases: impl IntoIterator<Item = &'a Case>) -> Counts {
        let mut counts = Counts::default();
        for case in cases {
            counts.tests += 1;
            match case.outcome {
                CaseOutcome::Passed => {}
                CaseOutcome::Failed { .. } => counts.failures += 1,
                CaseOutcome::Error { .. } => counts.errors += 1,
                CaseOutcome::Skipped { .. } => counts.skipped += 1,
            }
        }
        counts
    }

    fn attributes(&self) -> String {
        format!(
            "tests=\"{}\" failures=\"{}\" errors=\"{}\" skipped=\"{}\"",
            self.tests, self.failures, self.errors, self.skipped
        )
    }
}

fn write_suite(xml: &mut String, suite: &Suite) {
    xml.push_str(&format!(
        "  <testsuite name=\"{}\" {} time=\"{}\">\n",
        escape(&suite.name),
        Counts::of(&suite.cases).attributes(),
        seconds(suite.time)
    ));
    for case in &suite.cases {
        write_case(xml, &suite.name, case);
    }
    if !suite.system_out.is_empty() {
        xml.push_str(&format!(
            "    <system-out>{}</system-out>\n",
            escape(&suite.system_out.join("\n"))
        ));
    }
    xml.push_str("  </testsuite>\n");
}

fn write_case(xml: &mut String, suite: &str, case: &Case) {
    let open = format!(
        "    <testcase classname=\"{}\" name=\"{}\" time=\"{}\"",
        escape(suite),
        escape(&case.name),
        seconds(case.time)
    );
    let (tag, kind, text) = match &case.outcome {
        CaseOutcome::Passed => {
            xml.push_str(&format!("{open}/>\n"));
            return;
        }
        CaseOutcome::Skipped { message } => {
            xml.push_str(&format!(
                "{open}>\n      <skipped message=\"{}\"/>\n    </testcase>\n",
                escape(message)
            ));
            return;
        }
        CaseOutcome::Failed { kind, text } => ("failure", kind, text),
        CaseOutcome::Error { kind, text } => ("error", kind, text),
    };
    let message = text.lines().next().unwrap_or_default();
    xml.push_str(&format!(
        "{open}>\n      <{tag} type=\"{}\" message=\"{}\">{}</{tag}>\n    </testcase>\n",
        escape(kind),
        escape(message),
        escape(text)
    ));
}

/// Escapes text for XML content and double-quoted attributes. Apostrophes stay
/// as they are, so names like `#1 recv 'hello'` read well in raw XML.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn seconds(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64())
}

#[cfg(test)]
mod tests {
    use super::escape;

    #[test]
    fn escapes_markup_but_keeps_apostrophes() {
        assert_eq!(
            escape(r#"<a href="x">Tom & 'Jerry'</a>"#),
            "&lt;a href=&quot;x&quot;&gt;Tom &amp; 'Jerry'&lt;/a&gt;"
        );
    }
}
