use super::prelude::*;
use crate::api::registry;
use crate::api::snapshot_interceptors;
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn api_tag_dotted_paths_read_write_and_remove() {
    let mut root = ApiTag::compound([
        ("CustomName", ApiTag::String("Chrono Chest".into())),
        (
            "ForgeData",
            ApiTag::compound([("mana", ApiTag::Int(42))]),
        ),
    ]);

    assert_eq!(root.get_dotted("ForgeData.mana").and_then(ApiTag::as_i32), Some(42));
    assert!(root.set_dotted("ForgeData.nested.flag", ApiTag::from(true)));
    assert_eq!(
        root.get_dotted("ForgeData.nested.flag").and_then(ApiTag::as_bool),
        Some(true)
    );
    let removed = root.remove_dotted("ForgeData.mana");
    assert_eq!(removed, Some(ApiTag::Int(42)));
    assert!(root.get_dotted("ForgeData.mana").is_none());
}

#[test]
fn region_selectors_and_chunk_intersection_are_accurate() {
    let box_sel = RegionSelector::box_region(
        Some("minecraft:overworld".into()),
        [0, 60, 0],
        [31, 80, 31],
    );
    assert!(box_sel.contains_block("minecraft:overworld", [16, 70, 16]));
    assert!(!box_sel.contains_block("minecraft:the_nether", [16, 70, 16]));
    assert!(!box_sel.contains_block("minecraft:overworld", [32, 70, 16]));
    assert!(box_sel.may_intersect_chunk("minecraft:overworld", 1, 1));
    assert!(!box_sel.may_intersect_chunk("minecraft:overworld", 2, 1));

    let sphere = RegionSelector::Sphere {
        dim: None,
        center: [10.0, 64.0, 10.0],
        radius: 5.0,
    };
    assert!(sphere.contains_block("minecraft:overworld", [10, 64, 10]));
    assert!(!sphere.contains_block("minecraft:overworld", [20, 64, 10]));
    assert!(sphere.may_intersect_chunk("minecraft:overworld", 0, 0));
    assert!(!sphere.may_intersect_chunk("minecraft:overworld", 5, 5));

    let composed = RegionSelector::And(vec![
        RegionSelector::Dim("minecraft:overworld".into()),
        RegionSelector::Not(Box::new(RegionSelector::chunk_rect(None, [0, 0], [0, 0]))),
    ]);
    assert!(!composed.contains_block("minecraft:overworld", [5, 64, 5]));
    assert!(composed.contains_block("minecraft:overworld", [20, 64, 5]));
}

#[test]
fn id_matcher_patterns_and_player_selectors_match_expected() {
    let ns = IdMatcher::pattern("mymod:*");
    assert!(ns.matches("mymod:mana"));
    assert!(!ns.matches("minecraft:mana"));

    let pre = IdMatcher::pattern("minecraft:oak_*");
    assert!(pre.matches("minecraft:oak_planks"));
    assert!(!pre.matches("minecraft:spruce_planks"));

    assert!(IdMatcher::pattern("*").matches("anything:here"));

    let ps = PlayerSelector::Name("Alex".into());
    assert!(ps.matches(1, Some("alex"), false));
    assert!(!ps.matches(1, Some("Steve"), true));
    assert!(PlayerSelector::AnchorsOnly.matches(1, None, true));
    assert!(!PlayerSelector::AnchorsOnly.matches(1, None, false));
}

struct TestInterceptor {
    calls: Arc<AtomicUsize>,
    scope: Scope,
    priority: i32,
}

impl TimelineInterceptor for TestInterceptor {
    fn id(&self) -> &str {
        "test_mod:guard"
    }
    fn priority(&self) -> i32 {
        self.priority
    }
    fn scope(&self) -> Scope {
        self.scope
    }
    fn before_rollback(&self, _ctx: &mut PreRollbackContext) -> Decision {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Decision::Cancel("protected".into())
    }
}

struct TestProvider;
impl StateProvider for TestProvider {
    fn id(&self) -> &str {
        "test_mod:mana"
    }
    fn scope(&self) -> Scope {
        Scope::CurrentWorld
    }
    fn capture(&self, _ctx: &CaptureStateContext) -> Option<Vec<u8>> {
        Some(vec![1, 2, 3, 4])
    }
    fn restore(&self, _ctx: &RestoreStateContext, _payload: Option<&[u8]>) {}
}

#[test]
fn registry_orders_priorities_and_prunes_world_scope() {
    static TEST_GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = TEST_GUARD.lock().unwrap();
    clear_rules();
    let r_low = RuleBuilder::new("test_mod", "low")
        .priority(10)
        .scope(Scope::Process)
        .policy("world_time", true)
        .build();
    let r_high = RuleBuilder::new("test_mod", "high")
        .priority(50)
        .scope(Scope::CurrentWorld)
        .policy("world_time", false)
        .preserve_blocks_in_box(None, [0, 60, 0], [5, 70, 5])
        .build();

    let h_low = register_rule(r_low);
    let _h_high = register_rule(r_high);
    assert!(registry::has_active_rules());

    let plan = preview_plan("default", false, None);
    assert_eq!(plan.active_rules, vec!["test_mod:high", "test_mod:low"]);
    assert_eq!(plan.policy_overrides.get("world_time"), Some(&false));
    assert_eq!(plan.block_rule_count, 1);

    let calls = Arc::new(AtomicUsize::new(0));
    register_interceptor(Arc::new(TestInterceptor {
        calls: Arc::clone(&calls),
        scope: Scope::CurrentWorld,
        priority: 100,
    }));
    register_state_provider(Arc::new(TestProvider));
    assert!(registry::has_interceptors());
    assert!(registry::has_state_providers());

    let mut ctx = PreRollbackContext {
        reason: RollbackReason::HotkeyLoad,
        slot: "default".into(),
        target_game_time: 100,
        live_game_time: 200,
        live_dim: "minecraft:overworld".into(),
        target_dim: "minecraft:overworld".into(),
        is_scrub: false,
        overrides: RollbackOverrides::default(),
    };
    let decision = snapshot_interceptors()[0].before_rollback(&mut ctx);
    assert_eq!(decision, Decision::Cancel("protected".into()));
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    registry::prune_world_scoped();
    let remaining: Vec<_> = list_rules().into_iter().map(|s| s.id).collect();
    assert_eq!(remaining, vec!["test_mod:low"]);
    assert!(!registry::has_interceptors());
    assert!(!registry::has_state_providers());

    assert!(h_low.unregister());
    assert!(!registry::has_active_rules());
    let _ = BTreeMap::<String, ApiTag>::new();
}
