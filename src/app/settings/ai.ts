import { Component, OnInit, computed, effect, inject, signal } from '@angular/core';
import { toCommandError } from '../bank/bank.service';
import { CommandError } from '../bank/bank.models';
import { formatCents, formatMonthLong } from '../core/format';
import { STRINGS } from '../core/strings';
import { AiPreview, AiService, AiStatus } from './ai.service';

/** Micro-dollars as `0,01 USD`, rounded up so a small cost never shows as zero. */
export function formatMicroUsd(microusd: number): string {
  return formatCents(Math.ceil(microusd / 10_000), 'USD');
}

/** "Ajustes" section "Inteligencia" (ADR 0006). */
@Component({
  selector: 'app-ai',
  templateUrl: './ai.html',
  styleUrl: './ai.css',
})
export class Ai implements OnInit {
  private readonly service = inject(AiService);
  protected readonly a = STRINGS.settings.ai;
  protected readonly money = formatMicroUsd;

  protected readonly status = signal<AiStatus | null>(null);
  protected readonly busy = signal(false);
  protected readonly checking = signal(false);
  protected readonly checked = signal(false);
  protected readonly error = signal<CommandError | null>(null);

  /** The pasted key lives only here, until it is sent to the backend. */
  protected readonly key = signal('');
  protected readonly replacing = signal(false);
  protected readonly confirmingDelete = signal(false);

  protected readonly previews = signal<AiPreview[] | null>(null);

  protected readonly monthName = computed(() => {
    const month = this.status()?.month;
    return month ? formatMonthLong(month) : '';
  });
  protected readonly ratio = computed(() => {
    const s = this.status();
    return s && s.stop_microusd > 0
      ? Math.min(100, Math.round((s.spent_microusd / s.stop_microusd) * 100))
      : 0;
  });
  protected readonly spentByFeature = computed(
    () => this.status()?.features.filter((f) => f.spent_microusd > 0) ?? [],
  );

  constructor() {
    // "Categorías sugeridas" has spent something, or has left AI paused.
    effect(() => {
      if (this.service.usageTick() === 0) return;
      void this.service.status().then(
        (s) => this.status.set(s),
        () => undefined,
      );
    });
  }

  ngOnInit(): void {
    void this.service.status().then(
      (s) => this.status.set(s),
      (e: unknown) => this.error.set(toCommandError(e)),
    );
  }

  protected async save(event: Event): Promise<void> {
    event.preventDefault();
    const key = this.key();
    if (!key.trim()) return;
    this.key.set('');
    if (await this.run(() => this.service.saveKey(key))) this.replacing.set(false);
  }

  protected cancelReplace(): void {
    this.key.set('');
    this.replacing.set(false);
  }

  protected async deleteKey(): Promise<void> {
    this.confirmingDelete.set(false);
    await this.run(() => this.service.deleteKey());
  }

  protected async check(): Promise<void> {
    this.checking.set(true);
    const ok = await this.run(() => this.service.checkKey());
    this.checked.set(ok);
    this.checking.set(false);
  }

  /** The checkbox shows what the backend says, also when the change fails. */
  protected async toggle(event: Event): Promise<void> {
    const box = event.target as HTMLInputElement;
    const version = this.status()?.consent_version ?? 0;
    await this.run(() => this.service.setEnabled(box.checked, version));
    box.checked = this.status()?.enabled ?? false;
  }

  protected async toggleFeature(id: string, event: Event): Promise<void> {
    const box = event.target as HTMLInputElement;
    await this.run(() => this.service.setFeature(id, box.checked));
    box.checked = this.status()?.features.find((f) => f.id === id)?.enabled ?? false;
  }

  protected async togglePreview(): Promise<void> {
    if (this.previews()) {
      this.previews.set(null);
      return;
    }
    try {
      this.previews.set(await this.service.preview());
    } catch (e) {
      this.error.set(toCommandError(e));
    }
  }

  protected dismissError(): void {
    this.error.set(null);
  }

  private async run(action: () => Promise<AiStatus>): Promise<boolean> {
    this.busy.set(true);
    this.error.set(null);
    this.checked.set(false);
    try {
      this.status.set(await action());
      return true;
    } catch (e) {
      this.error.set(toCommandError(e));
      // A failed request can leave AI paused or some spending behind.
      await this.service.status().then(
        (s) => this.status.set(s),
        () => undefined,
      );
      return false;
    } finally {
      this.busy.set(false);
      this.service.statusTick.update((n) => n + 1);
    }
  }
}
