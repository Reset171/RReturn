use super::*;

pub trait SpawnScratchExt {
    fn rreturn_spawning_player_sections(&self) -> Vec<(u128, [i32; 3])>;
    fn rreturn_replay_spawn_tracker(&mut self, history: &[Vec<(u128, [i32; 3])>]);
}

impl SpawnScratchExt for Game<'_> {
    fn rreturn_spawning_player_sections(&self) -> Vec<(u128, [i32; 3])> {
        self.spawning_players()
            .into_iter()
            .map(|p| {
                let (x, z) = SpawnScratch::chunk(&p);
                (p.uuid, [x, p.position.y.floor() as i32 >> 4, z])
            })
            .collect()
    }

    fn rreturn_replay_spawn_tracker(&mut self, history: &[Vec<(u128, [i32; 3])>]) {
        let mut fresh = SpawnScratch::default();
        for step in history {
            for &(uuid, sec) in step {
                fresh.tracker.place(uuid, sec);
            }
            fresh
                .tracker
                .retain(|id| step.iter().any(|&(u, _)| u == id));
            fresh.tracker.run_updates();
        }
        self.spawn_scratch = fresh;
    }
}
