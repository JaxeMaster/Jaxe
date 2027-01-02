// The longer work of the backend, one job at a time, as the window has it.
import type { JobNews, Question } from "../bridge/types.ts";
import type { Text } from "./i18n.ts";

export interface Job {
  id: number;
  /** The action that started it, "area.action". */
  name: string;
  step?: Text;
  /** 0 to 1, when it is known how far the step is. */
  part?: number;
  question?: { number: number; question: Question };
}

export class Jobs {
  now: Job | undefined;
  #listeners = new Set<(news: JobNews) => void>();
  #waiting = new Map<number, (done: boolean) => void>();
  #ended = new Map<number, boolean>();
  #unheard: JobNews[] = [];

  receive(news: JobNews): void {
    if (news.type === "started") this.now = { id: news.id, name: news.name };
    else if (news.type === "ended") {
      if (this.now?.id === news.id) this.now = undefined;
      const done = news.outcome === "done";
      this.#waiting.get(news.id)?.(done);
      this.#waiting.delete(news.id);
      this.#ended.set(news.id, done);
    } else if (news.type !== "toast" && this.now?.id === news.id) {
      if (news.type === "step") this.now = { id: news.id, name: this.now.name, step: news.text, part: news.part ?? undefined };
      else this.now = { ...this.now, question: { number: news.number, question: news.question } };
    }
    // The backend may work before the window is built. Steps and questions are in `now`; these would be lost.
    if (!this.#listeners.size && (news.type === "toast" || news.type === "ended")) this.#unheard.push(news);
    for (const listener of [...this.#listeners]) listener(news);
  }

  /** Messages that came while nobody listened, once. */
  unheard(): JobNews[] {
    return this.#unheard.splice(0);
  }

  /** The question is not asked again when the window is built anew. */
  answered(number: number): void {
    if (this.now?.question?.number === number) this.now = { ...this.now, question: undefined };
  }

  /** Whether the job with this number did what it should, once it ended. */
  end(id: number): Promise<boolean> {
    const known = this.#ended.get(id);
    return known === undefined ? new Promise((resolve) => this.#waiting.set(id, resolve)) : Promise.resolve(known);
  }

  subscribe(listener: (news: JobNews) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }
}
