use crate::monitor::Monitor;
use crate::app::PartyConfig;
use crate::profiles::GUEST_NAMES;

#[derive(Clone, Default)]
pub struct Instance {
    pub slot: usize,
    pub devices: Vec<usize>,
    pub profname: String,
    /// Selected saved profile, or None for a guest
    pub profile: Option<String>,
    pub monitor: usize,
    pub width: u32,
    pub height: u32,
}

pub fn set_instance_resolutions(
    instances: &mut Vec<Instance>,
    primary_monitor: &Monitor,
    cfg: &PartyConfig,
) {
    let (basewidth, baseheight) = (primary_monitor.width(), primary_monitor.height());
    let playercount = instances.len();

    for instance in instances {
        let (mut w, mut h) = match playercount {
            1 => (basewidth, baseheight),
            2 => {
                if cfg.vertical_two_player {
                    (basewidth / 2, baseheight)
                } else {
                    (basewidth, baseheight / 2)
                }
            }
            _ => (basewidth / 2, baseheight / 2),
        };
        if h < 600 && cfg.gamescope_fix_lowres {
            let ratio = w as f32 / h as f32;
            h = 600;
            w = (h as f32 * ratio) as u32;
        }
        instance.width = w;
        instance.height = h;
    }
}

pub fn set_instance_resolutions_multimonitor(
    instances: &mut Vec<Instance>,
    monitors: &Vec<Monitor>,
    cfg: &PartyConfig,
) {
    let mut mon_playercounts: Vec<usize> = vec![0; monitors.len()];
    for instance in instances.iter() {
        let mon = instance.monitor;
        mon_playercounts[mon] += 1;
    }

    for instance in instances.iter_mut() {
        let playercount = mon_playercounts[instance.monitor];
        let (basewidth, baseheight) = (
            monitors[instance.monitor].width(),
            monitors[instance.monitor].height(),
        );

        let (mut w, mut h) = match playercount {
            1 => (basewidth, baseheight),
            2 => {
                if cfg.vertical_two_player {
                    (basewidth / 2, baseheight)
                } else {
                    (basewidth, baseheight / 2)
                }
            }
            _ => (basewidth / 2, baseheight / 2),
        };
        if h < 600 && cfg.gamescope_fix_lowres {
            let ratio = w as f32 / h as f32;
            h = 600;
            w = (h as f32 * ratio) as u32;
        }
        instance.width = w;
        instance.height = h;
    }
}

/// Reserve stable slots for mounts and prefixes even when games exit out of order.
pub fn reserve_instances(
    instances: &mut [Instance],
    active: &[Instance],
    tiled: bool,
) -> Result<(), String> {
    let mut used: Vec<_> = active.iter().map(|i| i.slot).collect();
    let mut names: Vec<_> = active.iter().map(|i| i.profname.clone()).collect();
    let mut guests: Vec<_> = GUEST_NAMES
        .iter()
        .map(|n| format!(".{n}"))
        .filter(|n| !names.contains(n))
        .collect();
    for instance in instances.iter_mut() {
        instance.slot = (0..).find(|slot| !used.contains(slot)).unwrap();
        used.push(instance.slot);
        instance.profname = match &instance.profile {
            Some(name) if names.contains(name) => {
                return Err(format!("Profile {name} is already in use."));
            }
            Some(name) => name.clone(),
            None if guests.is_empty() => return Err("No guest profiles available.".into()),
            None => guests.swap_remove(fastrand::usize(..guests.len())),
        };
        names.push(instance.profname.clone());
    }
    if tiled
        && instances.iter().any(|i| {
            active
                .iter()
                .chain(instances.iter())
                .filter(|other| other.monitor == i.monitor)
                .count()
                > 4
        })
    {
        return Err("KWin supports up to four players per monitor.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reuses_only_free_slots_and_guests() {
        let active = vec![Instance {
            slot: 1,
            profname: ".Joel".into(),
            ..Default::default()
        }];
        let mut next = vec![Instance::default(); 2];
        reserve_instances(&mut next, &active, true).unwrap();
        assert_eq!((next[0].slot, next[1].slot), (0, 2));
        assert_ne!(next[0].profname, next[1].profname);
        assert!(next.iter().all(|i| i.profname != ".Joel"));
    }

    #[test]
    fn respects_profile_and_monitor_reservations() {
        let mut active = vec![Instance::default(); 4];
        reserve_instances(&mut active, &[], true).unwrap();
        let mut next = Instance::default();
        assert!(reserve_instances(std::slice::from_mut(&mut next), &active, true).is_err());
        next.monitor = 1;
        next.profile = Some("Alice".into());
        reserve_instances(std::slice::from_mut(&mut next), &active, true).unwrap();
        active.push(next.clone());
        assert!(reserve_instances(&mut [next], &active, true).is_err());
    }
}
