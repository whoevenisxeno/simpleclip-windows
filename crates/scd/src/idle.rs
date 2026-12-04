//! "Record only while a game is open": watches for games and lets the recorder
//! rest the rest of the time.

/// The games that have been in front and are still running. Alt-tabbing out of
/// one keeps the recording going until it closes.
#[derive(Default)]
pub struct Watch {
    open: Vec<(u32, String)>,
}

impl Watch {
    /// Takes what is in front now (a process and, if it is a game, its name) and
    /// says which game, if any, is still open.
    pub fn step(
        &mut self,
        front: Option<(u32, Option<String>)>,
        alive: impl Fn(u32) -> bool,
    ) -> Option<&str> {
        self.open.retain(|(pid, _)| alive(*pid));
        if let Some((pid, Some(name))) = front {
            self.open.retain(|(p, _)| *p != pid);
            self.open.push((pid, name));
        }
        self.open.last().map(|(_, name)| name.as_str())
    }

    pub fn forget(&mut self) {
        self.open.clear();
    }
}

#[cfg(windows)]
pub fn spawn(daemon: crate::state::Daemon) {
    let watch = std::thread::Builder::new()
        .name("sc-idle".into())
        .spawn(move || run(daemon));
    if let Err(e) = watch {
        tracing::warn!(error = %e, "can't watch for games; recording all the time");
    }
}

#[cfg(windows)]
fn run(daemon: crate::state::Daemon) {
    let mut watch = Watch::default();
    loop {
        let (only, extra) = {
            let cfg = daemon.config.read().unwrap();
            (cfg.general.games_only, cfg.general.extra_games.clone())
        };
        if only {
            let front = crate::win::foreground_process().map(|(pid, exe)| {
                let full = crate::win::exclusive_fullscreen();
                (pid, crate::games::game_of(&exe, full, &extra))
            });
            let game = watch
                .step(front, crate::win::is_running)
                .map(str::to_string);
            daemon.set_waiting(game.is_none(), game.as_deref());
        } else {
            watch.forget();
            daemon.set_waiting(false, None);
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(pid: u32) -> Option<(u32, Option<String>)> {
        Some((pid, Some(format!("game {pid}"))))
    }

    #[test]
    fn nothing_is_recorded_until_a_game_comes_to_the_front() {
        let mut w = Watch::default();
        assert_eq!(w.step(Some((1, None)), |_| true), None);
        assert_eq!(w.step(None, |_| true), None);
        assert_eq!(w.step(game(7), |_| true), Some("game 7"));
    }

    #[test]
    fn alt_tabbing_out_keeps_going_until_the_game_closes() {
        let mut w = Watch::default();
        w.step(game(7), |_| true);
        assert_eq!(w.step(Some((1, None)), |_| true), Some("game 7"));
        assert_eq!(w.step(Some((1, None)), |pid| pid != 7), None);
    }

    #[test]
    fn a_second_game_keeps_it_going_after_the_first_closes() {
        let mut w = Watch::default();
        w.step(game(7), |_| true);
        w.step(game(8), |_| true);
        assert_eq!(w.step(None, |pid| pid != 8), Some("game 7"));
    }
}
