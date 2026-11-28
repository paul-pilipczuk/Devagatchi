pub const MAX_LEVEL: u8 = 100;

pub fn commit_xp(added: u64, deleted: u64, files: u64) -> u64 {
    let lines = added.saturating_add(deleted);
    if lines == 0 && files == 0 {
        return 0;
    }
    let line_bonus = lines.saturating_add(1).ilog2().min(12);
    10 + u64::from(line_bonus) + 2 * files.min(3)
}

#[derive(Debug, PartialEq, Eq)]
pub struct LevelProgress {
    pub level: u8,
    // XP toward the next level, or bonus XP at the level cap.
    pub earned: u64,
    pub needed: u64,
}

pub fn level_progress(mut xp: u64) -> LevelProgress {
    let mut needed = 30u64;
    for level in 1..MAX_LEVEL {
        if xp < needed {
            return LevelProgress {
                level,
                earned: xp,
                needed,
            };
        }
        xp -= needed;
        // Increase each level's cost by 11.5%, rounding the increase up.
        needed += (needed * 23).div_ceil(200);
    }
    LevelProgress {
        level: MAX_LEVEL,
        earned: xp,
        needed: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_xp_rewards_small_changes_and_bounds_large_ones() {
        assert_eq!(commit_xp(0, 0, 0), 0);
        assert_eq!(commit_xp(0, 1, 0), 11);
        assert_eq!(commit_xp(0, 0, 1), 12);
        assert_eq!(commit_xp(25, 0, 1), 16);
        assert_eq!(commit_xp(u64::MAX, u64::MAX, u64::MAX), 28);
    }

    #[test]
    fn level_progress_tracks_boundaries_and_max_level() {
        let almost = level_progress(29);
        assert_eq!((almost.level, almost.earned, almost.needed), (1, 29, 30));
        let next = level_progress(30);
        assert_eq!((next.level, next.earned, next.needed), (2, 0, 34));
        assert_eq!(level_progress(454).level, 10);
        assert_eq!(level_progress(14_118_116).level, 99);
        let max = level_progress(14_118_117);
        assert_eq!((max.level, max.earned, max.needed), (100, 0, 0));
        let bonus = level_progress(14_118_145);
        assert_eq!((bonus.level, bonus.earned, bonus.needed), (100, 28, 0));
        assert_eq!(level_progress(u64::MAX).earned, u64::MAX - 14_118_117);
    }
}
