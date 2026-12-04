use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Open,
    Replace,
    Close,
    Empty,
}

fn mode(physical: &Physical, op: &Op) -> Mode {
    match (physical.views.contains_key(&op.at), op.slice.is_some()) {
        (true, true) => Mode::Replace,
        (true, false) => Mode::Close,
        (false, true) => Mode::Open,
        (false, false) => Mode::Empty,
    }
}

fn compatible(first: &Op, next: &Op, n: usize) -> bool {
    first.at.checked_add(n * PAGE) == Some(next.at)
        && match (&first.slice, &next.slice) {
            (Some(a), Some(b)) => {
                Arc::ptr_eq(&a.section, &b.section) && a.index.checked_add(n) == Some(b.index)
            }
            (None, None) => true,
            _ => false,
        }
}

fn run(physical: &mut Physical, ops: &[Op], mode: Mode) -> bool {
    if mode == Mode::Empty {
        return true;
    }
    if !project_gpu::um::active() {
        return run_sections(physical, ops, mode);
    }
    let base = ops[0].at;
    let len = ops.len() * PAGE;
    if mode != Mode::Open {
        project_gpu::title_memory_unmapping(base, len);
    }
    let Some(first) = &ops[0].slice else {
        let Some(gone) = project_gpu::um::lazy::unbind(base, len) else {
            return false;
        };
        for op in ops {
            physical.views.remove(&op.at);
        }
        return gone;
    };
    first.section.settle(base);
    match project_gpu::um::lazy::bind(first.section.um, (first.index * PAGE) as u64, len, base) {
        Some(true) => {}
        _ => return false,
    }
    for op in ops {
        let s = op.slice.as_ref().unwrap();
        physical.views.insert(op.at, s.clone());
    }
    project_gpu::title_memory_remapped(base, len);
    for op in ops {
        let s = op.slice.as_ref().unwrap();
        project_gpu::title_memory_view(
            op.at,
            PAGE,
            s.section.handle as usize,
            (s.index * PAGE) as u64,
        );
    }
    static CALLS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let pages = CALLS[0].fetch_add(ops.len() as u64, Ordering::Relaxed) + ops.len() as u64;
    if mode == Mode::Replace {
        CALLS[2].fetch_add(ops.len() as u64, Ordering::Relaxed);
    }
    let runs = CALLS[1].fetch_add(1, Ordering::Relaxed) + 1;
    if runs.is_power_of_two() {
        tracing::info!(
            pages,
            runs,
            replacements = CALLS[2].load(Ordering::Relaxed),
            "lazy page binding runs"
        );
    }
    true
}

/// [`run`] in the sections model: a view of its own for each page.
fn run_sections(physical: &mut Physical, ops: &[Op], mode: Mode) -> bool {
    let base = ops[0].at;
    if mode != Mode::Open {
        project_gpu::title_memory_unmapping(base, ops.len() * PAGE);
    }
    if ops[0].slice.is_none() {
        let mut ok = true;
        for op in ops {
            if let Some(gone) = physical.views.remove(&op.at) {
                ok &= super::sections::unmap(op.at);
                drop(gone);
            }
        }
        return ok;
    }
    let mut done = 0;
    for op in ops {
        let slice = op.slice.as_ref().unwrap();
        let replacing = physical.views.contains_key(&op.at);
        let shown = super::sections::map(
            op.at,
            slice.section.handle,
            slice.index * PAGE,
            replacing,
        );
        if !shown {
            // What the page showed is gone (`sections::map`).
            physical.views.remove(&op.at);
            break;
        }
        physical.views.insert(op.at, slice.clone());
        done += 1;
    }
    if done != 0 {
        project_gpu::title_memory_remapped(base, done * PAGE);
        for op in &ops[..done] {
            let slice = op.slice.as_ref().unwrap();
            project_gpu::title_memory_view(
                op.at,
                PAGE,
                slice.section.handle as usize,
                (slice.index * PAGE) as u64,
            );
        }
    }
    done == ops.len()
}

pub(super) fn apply(physical: &mut Physical, ops: Vec<Op>) -> bool {
    let mut ops = ops.into_iter().peekable();
    let mut ok = true;
    while let Some(first) = ops.next() {
        let kind = mode(physical, &first);
        let mut group = vec![first];
        while ops
            .peek()
            .is_some_and(|p| mode(physical, p) == kind && compatible(&group[0], p, group.len()))
        {
            group.push(ops.next().unwrap());
        }
        if !run(physical, &group, kind) {
            tracing::warn!(
                at = format_args!("{:#x}", group[0].at),
                pages = group.len(),
                "the driver did not map pages in the table"
            );
            ok = false;
        }
    }
    ok
}
