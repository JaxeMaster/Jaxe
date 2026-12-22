use std::sync::OnceLock;

use jaxe_core::diagnostics::gpu::{Budget, CardMemory, Execution, Operation, Title, mib};

use super::accounts::{self, BudgetSample};

static ON_DEVICE_FAULT: OnceLock<fn(&Title)> = OnceLock::new();

pub fn on_device_fault(tell: fn(&Title)) {
    let _ = ON_DEVICE_FAULT.set(tell);
}

pub(super) fn enabled() -> bool {
    ON_DEVICE_FAULT.get().is_some()
}

pub(super) fn tell(title: &Title) {
    if let Some(tell) = ON_DEVICE_FAULT.get() {
        tell(title);
    }
}

fn operation(why: &str) -> Operation {
    match why.strip_prefix("VK_ERROR_DEVICE_LOST ") {
        Some("in vkQueueSubmit2") => Operation::QueueSubmit,
        Some("in ExecuteCommandLists") => Operation::ExecuteCommandLists,
        Some("in CommandQueue::Signal") => Operation::QueueSignal,
        Some("in vkGetSemaphoreCounterValue") => Operation::SemaphoreCounter,
        Some("in vkSignalSemaphore") => Operation::SemaphoreSignal,
        Some("in vkWaitSemaphores") => Operation::SemaphoreWait,
        Some("in vkWaitForFences") => Operation::FenceWait,
        Some("waiting for the arena") => Operation::ArenaWait,
        Some("waiting for card memory") => Operation::CardMemoryWait,
        Some("before PresentX" | "during PresentX" | "in vkQueuePresentKHR") => Operation::Present,
        _ => Operation::Other,
    }
}

pub(super) fn unfinished(why: &str, card: Option<(BudgetSample, bool)>) -> Title {
    let mut title = Title::default();
    title.vulkan.operation = operation(why);
    title.memory = card.map(|(card, ram_side_full)| CardMemory {
        vram_used_mib: mib(card.vram_used),
        vram_total_mib: mib(card.vram_total),
        gtt_used_mib: mib(card.gtt_used),
        gtt_total_mib: mib(card.gtt_total),
        evicted_vram_mib: mib(card.evicted_vram),
        budget: None,
        ram_side_full,
        card_unreached: crate::um::card_unreached(),
    });
    title
}

pub(super) fn budget() -> Option<Budget> {
    accounts::device_budget().map(|(used, budget)| Budget {
        used_mib: mib(used),
        budget_mib: mib(budget),
    })
}

pub(super) fn execution() -> Execution {
    let mut execution = Execution {
        frame: crate::frame::current(),
        presents: super::backend::presents_completed(),
        fences: super::fence::watched(),
        frame_generation: crate::frame_generation_running(),
        ..Execution::default()
    };
    super::sync::progress(&mut execution);
    execution
}
