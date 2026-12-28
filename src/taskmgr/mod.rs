//! Task manager: a light sampler (only runs while the panel is open) and the
//! panel. Windows' own Task Manager is untouched.

pub mod calc;
pub mod endtask;
pub mod explorer;
pub mod panel;
pub mod sampler;
pub(crate) mod sys;

#[cfg(test)]
mod ci {
    use super::*;
    use crate::config::SortBy;

    fn count(name: &str) -> usize {
        sys::ProcReader::default().read().iter().filter(|p| p.image.eq_ignore_ascii_case(name)).count()
    }

    fn until(what: &str, name: &str) {
        let t = std::time::Instant::now();
        while count(name) == 0 {
            assert!(t.elapsed().as_secs() < 15, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        println!("{what}: {name} after {:?}", t.elapsed());
    }

    /// CI only: MODE says what is set up on the machine.
    #[test]
    #[ignore = "ci"]
    fn ci_open() {
        println!("addon {:?} chosen {:?}", crate::files::addon("hypertask"), crate::files::chosen_task_manager());
        endtask::open_task_manager();
        let want = std::env::var("WANT").unwrap();
        until("opened", &want);
        std::thread::sleep(std::time::Duration::from_secs(2));
        println!("taskmgr {} hypertask {} procexp {}", count("taskmgr.exe"), count("hypertask.exe"), count("procexp.exe"));
        for other in ["taskmgr.exe", "hypertask.exe", "procexp.exe"] {
            assert_eq!(count(other), usize::from(other == want), "{other}");
        }
    }

    #[test]
    #[ignore = "ci"]
    fn ci_sample() {
        sampler::ci_print(SortBy::Name);
        sampler::ci_print(SortBy::Gpu);
    }
}
