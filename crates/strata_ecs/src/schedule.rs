use crate::error::SystemError;
use crate::system::{IntoSystem, System};
use crate::world::World;

/// Execution stages, run in this order each frame (FR-3.3).
///
/// - [`Stage::Startup`] runs once, before the first frame.
/// - [`Stage::FixedUpdate`] runs zero or more times per frame, once per fixed tick.
/// - [`Stage::Render`] is only a label here; renderer-facing systems are supplied by the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Once, at startup.
    Startup,
    /// Start of every frame.
    First,
    /// Every fixed simulation tick (deterministic gameplay and physics).
    FixedUpdate,
    /// Every frame, after fixed ticks (variable-rate logic).
    Update,
    /// Every frame: hand draw data to the renderer.
    Render,
    /// End of every frame.
    Last,
}

impl Stage {
    /// All stages in execution order.
    pub const ALL: [Self; 6] = [
        Self::Startup,
        Self::First,
        Self::FixedUpdate,
        Self::Update,
        Self::Render,
        Self::Last,
    ];

    const fn index(self) -> usize {
        self as usize
    }
}

/// Holds systems per [`Stage`] and runs them.
///
/// Systems run one at a time in registration order, so a schedule is deterministic (SRS §2.5).
/// Commands queued by a system are applied as soon as it returns, so the next system sees them.
#[derive(Default)]
pub struct Schedule {
    stages: [Vec<Box<dyn System>>; 6],
}

impl Schedule {
    /// Creates an empty schedule.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a system to `stage`, after the systems already there.
    ///
    /// # Errors
    /// Returns a [`SystemError`] if the system's parameters alias a component or resource
    /// (e.g. `Query<&mut A>` together with `Query<&A>`).
    pub fn add_system<M>(
        &mut self,
        stage: Stage,
        system: impl IntoSystem<M>,
    ) -> Result<&mut Self, SystemError> {
        self.stages[stage.index()].push(system.into_system()?);
        Ok(self)
    }

    /// Number of systems in `stage`.
    #[must_use]
    pub fn system_count(&self, stage: Stage) -> usize {
        self.stages[stage.index()].len()
    }

    /// Names of the systems in `stage`, in execution order.
    pub fn system_names(&self, stage: Stage) -> impl Iterator<Item = &'static str> + '_ {
        self.stages[stage.index()].iter().map(|s| s.name())
    }

    /// Runs every system in `stage`, applying deferred commands after each one.
    ///
    /// All systems run even if one fails; the first failure is returned.
    ///
    /// # Errors
    /// Returns the first [`SystemError`] raised, typically a missing resource.
    pub fn run_stage(&mut self, stage: Stage, world: &mut World) -> Result<(), SystemError> {
        let mut first_error = None;
        for system in &mut self.stages[stage.index()] {
            if let Err(error) = system.run(world) {
                first_error.get_or_insert(SystemError {
                    system: system.name(),
                    error,
                });
            }
            world.apply_commands();
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    // System functions take their parameters by value by design.
    #![allow(clippy::needless_pass_by_value)]

    use super::*;
    use crate::{Commands, EcsError, Entity, Query, Res, ResMut};

    #[derive(Debug, PartialEq, Clone, Copy)]
    struct Pos(i32);
    #[derive(Debug, PartialEq, Clone, Copy)]
    struct Vel(i32);
    #[derive(Default)]
    struct Log(Vec<&'static str>);

    fn move_system(mut q: Query<(&mut Pos, &Vel)>) {
        q.for_each(|(p, v)| p.0 += v.0);
    }

    fn conflicting_queries(_a: Query<&mut Pos>, _b: Query<&Pos>) {}
    fn conflicting_resources(_a: Res<Log>, _b: ResMut<Log>) {}
    fn two_command_queues(_a: Commands, _b: Commands) {}
    fn needs_missing_resource(_r: Res<u64>) {}

    #[test]
    fn aliasing_systems_are_rejected_at_registration() {
        let mut schedule = Schedule::new();
        let err = schedule
            .add_system(Stage::Update, conflicting_queries)
            .err()
            .expect("query conflict");
        assert!(err.system.contains("conflicting_queries"));
        assert!(matches!(err.error, EcsError::ConflictingAccess { .. }));
        assert!(err.to_string().contains("conflicting access"));

        assert!(
            schedule
                .add_system(Stage::Update, conflicting_resources)
                .is_err()
        );
        assert!(
            schedule
                .add_system(Stage::Update, two_command_queues)
                .is_err()
        );
        assert_eq!(schedule.system_count(Stage::Update), 0);
    }

    #[test]
    fn systems_run_in_registration_order_and_see_prior_commands() {
        fn spawn_one(mut commands: Commands, mut log: ResMut<Log>) {
            log.0.push("spawn");
            commands.spawn((Pos(0), Vel(5)));
        }
        fn count(q: Query<Entity>, positions: Query<&Pos>, mut log: ResMut<Log>) {
            assert_eq!(q.count(), 0, "Entity alone matches nothing");
            log.0.push(if positions.count() == 1 {
                "saw 1"
            } else {
                "saw other"
            });
        }

        let mut world = World::new();
        world.insert_resource(Log::default());
        let mut schedule = Schedule::new();
        schedule
            .add_system(Stage::Update, spawn_one)
            .unwrap()
            .add_system(Stage::Update, count)
            .unwrap()
            .add_system(Stage::Update, move_system)
            .unwrap();

        let names: Vec<_> = schedule.system_names(Stage::Update).collect();
        assert_eq!(names.len(), 3);
        assert!(names[0].ends_with("spawn_one"));

        schedule.run_stage(Stage::Update, &mut world).unwrap();
        assert_eq!(world.resource::<Log>().unwrap().0, vec!["spawn", "saw 1"]);
        let q = world.query::<&Pos>().unwrap();
        assert_eq!(q.iter().copied().collect::<Vec<_>>(), vec![Pos(5)]);
    }

    #[test]
    fn missing_resource_is_reported_and_other_systems_still_run() {
        let mut world = World::new();
        let e = world.spawn((Pos(0), Vel(1)));
        let mut schedule = Schedule::new();
        schedule
            .add_system(Stage::FixedUpdate, needs_missing_resource)
            .unwrap()
            .add_system(Stage::FixedUpdate, move_system)
            .unwrap();

        let err = schedule
            .run_stage(Stage::FixedUpdate, &mut world)
            .unwrap_err();
        assert_eq!(err.error, EcsError::MissingResource { type_name: "u64" });
        assert_eq!(
            *world.get::<Pos>(e).unwrap(),
            Pos(1),
            "later system still ran"
        );
    }

    #[test]
    fn closures_and_zero_parameter_systems() {
        let mut schedule = Schedule::new();
        schedule.add_system(Stage::Last, || {}).unwrap();
        schedule
            .add_system(Stage::Last, |mut log: ResMut<Log>| log.0.push("closure"))
            .unwrap();
        let mut world = World::new();
        world.insert_resource(Log::default());
        schedule.run_stage(Stage::Last, &mut world).unwrap();
        schedule.run_stage(Stage::First, &mut world).unwrap(); // Empty stage is fine.
        assert_eq!(world.resource::<Log>().unwrap().0, vec!["closure"]);
    }

    #[test]
    fn commands_cover_insert_remove_despawn_and_add() {
        fn edit(q: Query<(Entity, &Pos)>, mut commands: Commands) {
            for (entity, pos) in q.iter() {
                match pos.0 {
                    0 => commands.insert(entity, Vel(7)),
                    1 => commands.remove::<Pos>(entity),
                    _ => commands.despawn(entity),
                }
            }
            commands.add(|world: &mut World| {
                world.insert_resource(99u8);
            });
        }
        let mut world = World::new();
        let a = world.spawn((Pos(0),));
        let b = world.spawn((Pos(1),));
        let c = world.spawn((Pos(2),));
        let mut schedule = Schedule::new();
        schedule.add_system(Stage::Update, edit).unwrap();
        schedule.run_stage(Stage::Update, &mut world).unwrap();

        assert_eq!(*world.get::<Vel>(a).unwrap(), Vel(7));
        assert!(!world.has::<Pos>(b) && world.is_alive(b));
        assert!(!world.is_alive(c));
        assert_eq!(*world.resource::<u8>().unwrap(), 99);
    }

    /// SRS §2.5: the same initial state and inputs give identical state after N ticks.
    #[test]
    fn fixed_ticks_are_deterministic() {
        fn spawn_and_despawn(q: Query<(Entity, &Pos)>, mut commands: Commands, tick: Res<u32>) {
            for (entity, pos) in q.iter() {
                if pos.0 > 40 {
                    commands.despawn(entity);
                }
            }
            if tick.is_multiple_of(3) {
                let t = i32::try_from(*tick % 30).unwrap();
                commands.spawn((Pos(t), Vel(t % 5 + 1)));
            }
        }

        let run = || {
            let mut world = World::new();
            world.insert_resource(0u32);
            let mut schedule = Schedule::new();
            schedule
                .add_system(Stage::FixedUpdate, move_system)
                .unwrap()
                .add_system(Stage::FixedUpdate, spawn_and_despawn)
                .unwrap();
            for tick in 0..200u32 {
                *world.resource_mut::<u32>().unwrap() = tick;
                schedule.run_stage(Stage::FixedUpdate, &mut world).unwrap();
            }
            let q = world.query::<(Entity, &Pos, &Vel)>().unwrap();
            q.iter().map(|(e, p, v)| (e, *p, *v)).collect::<Vec<_>>()
        };

        let first = run();
        assert_ne!(first.len(), 0);
        assert_eq!(first, run());
    }
}
