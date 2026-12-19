//! Compare whole-unit samples against a median from comparable runs.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Informative,
    Pass,
    Warn,
    Block,
}

pub fn compare(cpu: bool, history: &mut [u64], sample: u64) -> Verdict {
    if history.len() < 20 {
        return Verdict::Informative;
    }
    history.sort_unstable();
    let median_twice =
        u128::from(history[history.len() / 2]) + u128::from(history[(history.len() - 1) / 2]);
    let scaled = u128::from(sample) * 200;
    let (warn, block) = if cpu { (102, 105) } else { (105, 110) };
    if scaled >= block * median_twice {
        Verdict::Block
    } else if scaled >= warn * median_twice {
        Verdict::Warn
    } else {
        Verdict::Pass
    }
}

#[test]
fn detects_regression_only_with_history() {
    use Verdict::*;
    for (cpu, warn, block) in [(true, 102, 105), (false, 105, 110)] {
        assert_eq!(compare(cpu, &mut [100; 19], block), Informative);
        assert_eq!(compare(cpu, &mut [100; 20], 100), Pass);
        assert_eq!(compare(cpu, &mut [100; 20], warn), Warn);
        assert_eq!(compare(cpu, &mut [100; 20], block), Block);
    }
}
