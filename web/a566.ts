/*! Copyright (c) 2016 Tony Kuzub, contributor and maintainer (1@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). */
/**
 * The A566 rack's client: the TAP does the automatic mixing (A566.WBSps.ca/rust, /api/a566). Polled ten times a second
 * while the rack shows; a change is shown at once and sent, the next poll has the TAP's word.
 */

import { ShownTimer } from '../../src/modules/visible-loop';

const DAEMON = 'http://localhost:8467';

export interface AmCh {
  ch: number; name: string; flow: string; label: string; sens_db: number; weight_db: number;
  /** FOCUS 0 … 1: the whole band … the voice band only */
  focus: number; mute: boolean;
  /** in the automix (false: removed, straight through) */
  auto: boolean;
  /** DIALOG: someone talking into it now */
  /** A, B, C: its automixer; X: a ducker (dipped duck_db while anyone in A … C talks) */
  group: 'A' | 'B' | 'C' | 'X'; duck_db: number;
  /** the mix assigns, BUS 1 … 4 */
  buses: boolean[];
  dialog: boolean; dbfs: number; gain_db: number;
}
export interface Bus { flow: string; out_db: number; dbfs: number }
export interface A566 { channels: AmCh[]; hold: boolean; nom: Record<string, number>; buses: Bus[]; error: string }

export const NAMES = ['HOST', 'SIDEKICK', 'GUEST 1', 'GUEST 2', 'GUEST 3', 'GUEST 4', 'REMOTE 1', 'REMOTE 2'];
export const WEIGHT_MIN = -20, WEIGHT_MAX = 10, DUCK_MIN = -40, DUCK_MAX = 0;
export const GROUPS = ['A', 'B', 'C', 'X'] as const;
export const BUSES = 4;
/** the rack's own outputs, BUS 1 … 4: an input may not take them */
export const OWN = [1, 2, 3, 4].map((j) => `wbs-a566-bus${j}`);

const fresh = (ch: number): AmCh => ({ ch, name: NAMES[ch - 1], flow: '', label: '', sens_db: 0, weight_db: 0, focus: 0.5, mute: false, auto: true, group: 'A', duck_db: -15, buses: [true, false, false, false], dialog: false, dbfs: -120, gain_db: -120 });

class A566Client {
  s: A566 = { channels: [], hold: true, nom: {}, buses: [], error: '' };
  online = false;
  stamp = 0;
  private listeners = new Set<() => void>();
  private shape = '';
  private timer = new ShownTimer(100, () => void this.poll());
  private busy = false;

  onChange(cb: () => void): void { this.listeners.add(cb); }
  private emit(): void { this.listeners.forEach((cb) => cb()); }
  watch(el: Element): void { this.timer.watch(el); }
  ch(n: number): AmCh { return this.s.channels.find((c) => c.ch === n) ?? fresh(n); }

  private async poll(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    try {
      const d = await (await fetch(`${DAEMON}/api/a566`, { cache: 'no-store' })).json();
      this.s = { channels: d.channels ?? [], hold: d.hold ?? true, nom: d.nom ?? {}, buses: d.buses ?? [], error: d.error ?? '' };
      this.online = true;
      this.stamp++;
    } catch {
      if (this.online) { this.online = false; this.stamp++; this.shape = ''; this.emit(); }
      else if (!this.shape) { this.shape = 'off'; this.emit(); }
      return;
    } finally {
      this.busy = false;
    }
    // drawn again when anything but the lamps and bars changed
    const shape = JSON.stringify([this.s.channels.map((c) => [c.flow, c.label, c.mute, c.auto, c.group, c.buses]), this.s.error]);
    if (shape !== this.shape) { this.shape = shape; this.emit(); }
  }

  /** Send a change ({ch, …}); shown at once. */
  set(body: Record<string, unknown>): void {
    if (!this.online) return;
    const c = this.s.channels.find((x) => x.ch === body.ch);
    if (c) Object.assign(c, body);
    this.stamp++;
    void fetch(`${DAEMON}/api/a566`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }).catch(() => {});
  }
}

export const a566 = new A566Client();
