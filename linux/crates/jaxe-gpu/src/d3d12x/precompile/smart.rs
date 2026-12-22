use super::super::object_store::catalog::History;
use super::super::objects::warm;
use super::*;

type Past = HashMap<[u8; 32], History>;
pub(super) const ESSENTIAL: &str = "essential-v1";
const STARTUP: usize = 768;

fn early(index: usize, past: Option<&History>) -> bool {
    index < STARTUP || past.is_some_and(|p| p.phase <= 1 || (p.phase == 2 && (p.runs >= 2 || p.waits >= 16_000)))
}

pub(super) fn essentials(uses: &mut Vec<Use>, history: &Past) {
    let mut index = 0;
    uses.retain(|u| {
        let keep = early(index, history.get(&u.key));
        index += 1;
        keep
    });
}

fn priorities(
    uses: &[Use],
    jobs: &[Option<Job>],
    history: &Past,
    costs: &HashMap<[u8; 32], u64>,
) -> HashMap<Job, (u8, u64)> {
    let mut result = HashMap::new();
    for (index, (u, job)) in uses.iter().zip(jobs).enumerate() {
        let Some(job) = job else { continue };
        let past = history.get(&u.key);
        let tier = u8::from(!early(index, past));
        let score = past
            .copied()
            .unwrap_or_default()
            .priority(costs.get(&u.key).copied().unwrap_or_default());
        let entry = result.entry(*job).or_insert((tier, score));
        entry.0 = entry.0.min(tier);
        entry.1 = entry.1.max(score);
    }
    result
}

pub(super) fn ordered(
    jobs: Vec<Job>,
    first: usize,
    uses: &[Use],
    use_jobs: &[Option<Job>],
    history: &Past,
    costs: &HashMap<[u8; 32], u64>,
) -> Vec<(u8, Job)> {
    let priority = priorities(uses, use_jobs, history, costs);
    let mut ranked: Vec<(u8, u64, Job)> = jobs
        .into_iter()
        .enumerate()
        .map(|(index, job)| {
            let (tier, score) = priority.get(&job).copied().unwrap_or((if index < first { 1 } else { 2 }, 0));
            (tier, score, job)
        })
        .collect();
    ranked.sort_by_key(|&(tier, score, _)| (tier, Reverse(score)));
    ranked.into_iter().map(|(tier, _, job)| (tier, job)).collect()
}

pub(in crate::d3d12x) fn continue_when_idle(game: &Path) -> Result<(), String> {
    let Some(vk) = super::super::backend::initialized().filter(|v| v.keeps_objects()) else {
        return Ok(());
    };
    let Some(catalog) = vk.object_store.catalog.as_ref() else {
        return Ok(());
    };
    let (mut uses, _, _) = first_use::uses();
    let history = catalog.history();
    first_use::to_host(&mut uses);
    warm::yield_to_title();
    let db = Shipped::open(game)?;
    let (programs, _) = Programs::open(db, uses)?;
    let (jobs, use_jobs, first) = plan_jobs(&programs, false);
    let costs = catalog.costs();
    let jobs = ordered(jobs, first, &programs.uses, &use_jobs, &history, &costs);
    let blocked = catalog.blocked();
    let mut built = HashSet::new();
    let mut total = 0;
    for (_, job) in jobs {
        warm::yield_to_title();
        if !vk.keeps_objects() {
            break;
        }
        if let Job::Use(i) = job
            && catalog.covered(&programs.uses[i].key)
        {
            continue;
        }
        let Ok(ready) = prepare(&programs, job) else { continue };
        let Some(key) = ready.key() else { continue };
        if let Ready::Compute(cs, counted) = &ready
            && super::super::backend::shader_target().nvidia_shapes
        {
            let input = pipeline::compute_stage_input(vk, cs, *counted);
            if vk.planned_compute_family(&input.key())
                || vk
                    .stored_merged(&input.key())
                    .is_some_and(|(translation, _)| vk.object_is_stored(&StageInput { translation, ..input }.key()))
            {
                continue;
            }
        }
        if !built.insert(key) || catalog.covered(&key) || blocked.contains_key(&key) {
            continue;
        }
        if classify_job(&programs, job).weight == JobWeight::Heavy && warm::available() < (6 << 30) {
            continue;
        }
        warm::yield_to_title();
        if !catalog.pending(&key) {
            continue;
        }
        let start = Instant::now();
        let ((result, refusal), objects, _) = super::super::object_store::catalog::recording(|| ready.build());
        let status = Outcome::of(result, refusal.as_ref());
        catalog.job(&key, &objects, start.elapsed().as_micros() as u64, status);
        total += 1;
    }
    tracing::info!(total, "background shader preparation finished");
    Ok(())
}
