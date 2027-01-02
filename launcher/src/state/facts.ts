// What the backend found out and the window shows: the hardware, the plan of the next launch, whether the game runs.
// An area names its facts by adding them to `Facts`:
//
//   declare module "../../state/facts.ts" { interface Facts { hardware: Hardware } }

// eslint-disable-next-line @typescript-eslint/no-empty-object-type
export interface Facts {}

export type Known = Readonly<Partial<Facts>>;

export class FactStore {
  #known: Record<string, unknown>;
  #listeners = new Set<(name: string) => void>();

  constructor(start: Record<string, unknown>) {
    this.#known = { ...start };
  }

  /** All of them. One that is not known yet is missing. */
  get known(): Known {
    return this.#known as Known;
  }

  receive(name: string, value: unknown): void {
    this.#known = { ...this.#known, [name]: value ?? undefined };
    for (const listener of [...this.#listeners]) listener(name);
  }

  subscribe(listener: (name: string) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }
}
