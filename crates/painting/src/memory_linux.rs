//! Linux reports machine-wide free memory even in a constrained process.
//! Account for the process address space and each enclosing cgroup v2 limit.
use std::{
    fs,
    path::{Component, Path},
};

fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn budget(limit: u64, used: u64, reserve: bool) -> u64 {
    let overhead = if reserve {
        (limit / 32).min(32 << 20)
    } else {
        0
    };
    limit.saturating_sub(used).saturating_sub(overhead)
}

fn address_space(
    limits: &str,
    status: impl FnOnce() -> Option<String>,
    reserve: bool,
) -> Option<u64> {
    let limit = limits
        .lines()
        .find_map(|line| line.strip_prefix("Max address space"))?;
    let bytes = limit.split_whitespace().next()?.parse().ok()?;
    let status = status()?;
    let used = status
        .lines()
        .find_map(|line| line.strip_prefix("VmSize:"))?;
    let kb: u64 = used.split_whitespace().next()?.parse().ok()?;
    Some(budget(bytes, kb.saturating_mul(1024), reserve))
}

fn cgroup(root: &Path, groups: &str, reserve: bool) -> Option<u64> {
    let group = groups.lines().find_map(|line| line.strip_prefix("0::"))?;
    let mut dir = root.to_path_buf();
    // In a cgroup namespace the path can be outside the mounted tree.
    for entry in Path::new(group).components() {
        match entry {
            Component::RootDir => (),
            Component::Normal(name) => dir.push(name),
            _ => {
                dir = root.to_owned();
                break;
            }
        }
    }
    dir.ancestors()
        .take_while(|p| p.starts_with(root))
        .filter_map(|p| {
            let limit = number(&p.join("memory.max"))?;
            let used = number(&p.join("memory.current"))?;
            Some(budget(limit, used, reserve))
        })
        .min()
}

pub(super) fn remaining(reserve: bool) -> Option<u64> {
    let process = fs::read_to_string("/proc/self/limits")
        .ok()
        .and_then(|limits| {
            address_space(
                &limits,
                || fs::read_to_string("/proc/self/status").ok(),
                reserve,
            )
        });
    let group = fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|groups| cgroup(Path::new("/sys/fs/cgroup"), &groups, reserve));
    process.into_iter().chain(group).min()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_soft_address_space_limit_counts_the_existing_process_once() {
        let status = || Some("VmSize: 10240 kB\n".to_owned());
        let limits = "Max address space   67108864   134217728   bytes";
        assert_eq!(address_space(limits, status, false), Some(54 << 20));
        assert_eq!(address_space(limits, status, true), Some(52 << 20));
        assert_eq!(
            address_space(
                "Max address space unlimited unlimited bytes",
                || panic!(),
                true
            ),
            None
        );
        assert_eq!(
            address_space("Max address space 10 20 bytes", status, false),
            Some(0)
        );
    }

    #[test]
    fn tighter_parent_budget_applies_even_with_an_unlimited_child() {
        let root = std::env::temp_dir().join(format!("pentimento-cgroup-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let child = root.join("user/app");
        fs::create_dir_all(&child).unwrap();
        fs::write(child.join("memory.max"), "max").unwrap();
        fs::write(root.join("user/memory.max"), "2048").unwrap();
        fs::write(root.join("user/memory.current"), "512").unwrap();
        fs::write(root.join("memory.max"), "4096").unwrap();
        fs::write(root.join("memory.current"), "2048").unwrap();
        assert_eq!(cgroup(&root, "0::/user/app\n", false), Some(1536));
        assert_eq!(cgroup(&root, "0::/../outside\n", false), Some(2048));
        fs::remove_dir_all(&root).unwrap();
    }
}
