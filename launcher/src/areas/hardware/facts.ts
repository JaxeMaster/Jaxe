// The Rust side is src-tauri/src/hardware.

export interface Hardware {
  gpu: string;
  generation: "RDNA4" | "RDNA3.5" | "RDNA3" | "RDNA2" | "Other";
  isAmd: boolean;
  driver: string;
  /** Gigabytes; 0 when unknown. */
  vramGb: number;
  ramGb: number;
  /** A text key. */
  ramNotice: string | null;
  threads: number;
  cpu: string;
}

declare module "../../state/facts.ts" {
  interface Facts {
    hardware: Hardware;
  }
}
