//! Reruns: a round runs the jobs again for the picked boxes alone, and its
//! results replace theirs.

use std::borrow::Cow;

use anyhow::Result;
use dev_tui::test_run::Pick;

use super::ports::free_port;
use super::suite_output::records_test;
use super::{Job, Launch, Outcome, RunResult, TestList, TestStatus};

/// The jobs of a rerun: each launch's sizes that have a pick, told which
/// tests to run. A column this machine skipped has nothing to run again.
pub(super) fn picked_jobs(jobs: &[Job], picks: &[Pick]) -> Vec<Job> {
    jobs.iter()
        .filter_map(|job| {
            let Job::Run { platform, launches, create, device } = job else { return None };
            let launches: Vec<Launch> = launches
                .iter()
                .filter_map(|launch| {
                    let sizes: Vec<_> = launch
                        .sizes
                        .iter()
                        .filter_map(|size| {
                            let pick = picks.iter().find(|p| p.column == size.column)?;
                            let mut size = size.clone();
                            // No cases means the whole column.
                            size.picked = (!pick.cases.is_empty()).then(|| pick.cases.clone());
                            Some(size)
                        })
                        .collect();
                    (!sizes.is_empty()).then(|| Launch { sizes, ..launch.clone() })
                })
                .collect();
            (!launches.is_empty()).then(|| Job::Run {
                platform: platform.clone(),
                launches,
                create: create.clone(),
                device: device.clone(),
            })
        })
        .collect()
}

/// The ports of workers 1… in `round`: `first`'s in the first, new ones in
/// each after it. A worker's static page server is a thread that serves until
/// the runner exits, so a later round can't bind an earlier one's port, and
/// its browser would load the old page, which names a relay that is gone.
pub(super) fn worker_ports(first: &[u16], round: u32) -> Result<Vec<u16>> {
    if round == 1 {
        return Ok(first.to_vec());
    }
    first.iter().map(|_| free_port()).collect()
}

/// `tests` cut to the picked ones, where a column has picks. A suite that
/// couldn't be listed is taken to hold them all.
pub(super) fn narrowed<'a>(tests: &'a TestList, picked: Option<&[String]>) -> Cow<'a, TestList> {
    let Some(picked) = picked else { return Cow::Borrowed(tests) };
    if tests.all.is_empty() {
        return Cow::Owned(TestList { all: picked.to_vec(), ignored: Default::default() });
    }
    Cow::Owned(TestList {
        all: tests.all.iter().filter(|t| picked.contains(t)).cloned().collect(),
        ignored: tests.ignored.clone(),
    })
}

/// The picked tests the suite on disk no longer has.
pub(super) fn vanished<'a>(tests: &TestList, picked: Option<&'a [String]>) -> Vec<&'a String> {
    match picked {
        Some(picked) if !tests.all.is_empty() => picked.iter().filter(|p| !tests.all.contains(p)).collect(),
        _ => Vec::new(),
    }
}

/// `previous` with the tests of `next` replaced by how they went this time.
/// A column passes when each of its tests' latest result is not a failure
/// and every test it planned has one.
pub(super) fn merge(mut previous: Vec<RunResult>, next: Vec<RunResult>) -> Vec<RunResult> {
    for next in next {
        let Some(old) = previous.iter_mut().find(|r| r.column == next.column) else {
            previous.push(next);
            continue;
        };
        for (name, status) in &next.tests {
            match old.tests.iter_mut().find(|(t, _)| t == name) {
                Some(entry) => {
                    if entry.1 == TestStatus::Failed && *status == TestStatus::Ok && !old.reran.contains(name) {
                        old.reran.push(name.clone());
                    }
                    entry.1 = *status;
                }
                None => old.tests.push((name.clone(), *status)),
            }
            if *status == TestStatus::Failed {
                old.reran.retain(|r| r != name);
            }
        }
        old.not_applicable.retain(|(t, _)| !next.tests.iter().any(|(name, _)| records_test(t, name)));
        old.not_applicable.extend(next.not_applicable);
        for test in next.planned {
            if !old.planned.contains(&test) {
                old.planned.push(test);
            }
        }
        old.trace = next.trace.or(old.trace.take());

        let has = |status| next.tests.iter().any(|(_, s)| *s == status);
        let failed = old.tests.iter().any(|(_, s)| *s == TestStatus::Failed);
        let unrun = old.planned.iter().any(|t| !old.tests.iter().any(|(name, _)| name == t));
        old.outcome = match next.outcome {
            Outcome::Error(why) => Outcome::Error(why),
            Outcome::Skipped(why) => Outcome::Skipped(why),
            Outcome::Failed(code) if failed => Outcome::Failed(code),
            // The suite failed without naming a test: it crashed.
            Outcome::Failed(code) if !has(TestStatus::Failed) => Outcome::Failed(code),
            _ if failed => Outcome::Failed(Some(101)),
            // A rerun of some of its boxes leaves the rest unrun.
            _ if unrun && old.outcome != Outcome::Passed => old.outcome.clone(),
            _ => Outcome::Passed,
        };
    }
    previous.sort_by_key(|r| r.column);
    previous
}

#[cfg(test)]
mod tests {
    use super::super::{stop, summarize};
    use super::*;

    fn result(outcome: Outcome, tests: &[(&str, TestStatus)]) -> RunResult {
        let mut r = RunResult::new("phone", outcome);
        r.tests = tests.iter().map(|(n, s)| (n.to_string(), *s)).collect();
        r.planned = vec!["a".into(), "b".into()];
        r
    }

    use TestStatus::{Failed, Ok as Passed};

    fn after(first: RunResult, then: RunResult) -> (String, i32) {
        summarize(&merge(vec![first], vec![then]))
    }

    #[test]
    fn a_test_that_passes_on_a_rerun_passes_the_run_and_is_named() {
        let first = result(Outcome::Failed(Some(101)), &[("a", Passed), ("b", Failed)]);
        let (text, code) = after(first, result(Outcome::Passed, &[("b", Passed)]));
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("PASS   phone") && text.contains("reran b: passed"), "{text}");
    }

    #[test]
    fn a_test_that_fails_twice_fails_the_run() {
        let first = result(Outcome::Failed(Some(101)), &[("a", Passed), ("b", Failed)]);
        let (text, code) = after(first, result(Outcome::Failed(Some(101)), &[("b", Failed)]));
        assert_eq!(code, 101, "{text}");
        assert!(text.contains("failed b") && !text.contains("reran"), "{text}");
    }

    #[test]
    fn one_test_of_a_column_rerun_leaves_the_others_failure() {
        let first = result(Outcome::Failed(Some(101)), &[("a", Failed), ("b", Failed)]);
        let (text, code) = after(first, result(Outcome::Passed, &[("b", Passed)]));
        assert_eq!(code, 101, "{text}");
        assert!(text.contains("failed a") && !text.contains("failed b"), "{text}");
    }

    #[test]
    fn a_column_that_errored_and_then_passed_passes() {
        let first = result(Outcome::Error("the app never came up".into()), &[]);
        let (text, code) = after(first.clone(), result(Outcome::Passed, &[("a", Passed), ("b", Passed)]));
        assert_eq!(code, 0, "{text}");
        // Rerunning only some of its boxes leaves it in error.
        let (text, code) = after(first, result(Outcome::Passed, &[("a", Passed)]));
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("the app never came up"), "{text}");
    }

    #[test]
    fn a_stopped_rerun_says_it_was_stopped() {
        let first = result(Outcome::Failed(Some(101)), &[("a", Passed), ("b", Failed)]);
        let (text, code) = after(first, result(Outcome::Error(stop::STOPPED.into()), &[]));
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("stopped before it finished"), "{text}");
    }

    #[test]
    fn a_rerun_could_not_bind_its_static_workers_ports() {
        // The first round's page server still holds its port.
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let first = [held.local_addr().unwrap().port()];
        assert_eq!(worker_ports(&first, 1).unwrap(), first);
        let again = worker_ports(&first, 2).unwrap();
        assert_eq!(again.len(), 1);
        std::net::TcpListener::bind(("127.0.0.1", again[0])).expect("a port the next server can bind");
    }

    fn list(all: &[&str]) -> TestList {
        TestList { all: all.iter().map(|s| s.to_string()).collect(), ignored: Default::default() }
    }

    /// A rerun of two boxes in different columns runs those tests alone, by
    /// exact name, including ignored ones when a picked test is bound to a
    /// platform.
    #[test]
    fn picks_select_their_tests_alone() {
        use super::super::{exact_selection, planned_tests};
        let bound = "c::robot_only_web";
        let mut tests = list(&["a", "b", bound]);
        tests.ignored.insert(bound.to_string());
        let args = |picked: &[String]| {
            let narrowed = narrowed(&tests, Some(picked));
            let (planned, elsewhere) = planned_tests(&narrowed, "web", None, &[]);
            exact_selection(planned, elsewhere).args.unwrap()
        };
        assert_eq!(args(&["b".into()]), ["--exact", "b"]);
        assert_eq!(args(&[bound.into()]), ["--include-ignored", "--exact", bound]);
        assert_eq!(vanished(&tests, Some(&["a".to_string(), "gone".to_string()])), ["gone"]);
    }
}
