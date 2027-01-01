import { Component, ElementRef, computed, effect, inject, signal, untracked, viewChild } from '@angular/core';
import { CommandError } from '../bank/bank.models';
import { toCommandError } from '../bank/bank.service';
import { formatDate } from '../core/format';
import { STRINGS } from '../core/strings';
import { CategoryOption } from '../ledger/ledger.models';
import { LedgerService } from '../ledger/ledger.service';
import { AiEvaluation, AiLabelsOverview, AiProposal, AiService } from './ai.service';

const PAGE = 10;

interface Option {
  id: number;
  label: string;
}

/** "Categorías sugeridas" in Ajustes (docs/decisions/phase-c.md). */
@Component({
  selector: 'app-ai-labels',
  templateUrl: './ai-labels.html',
  styleUrls: ['./ai.css', './ai-labels.css'],
})
export class AiLabels {
  private readonly service = inject(AiService);
  private readonly ledger = inject(LedgerService);
  protected readonly a = STRINGS.settings.aiLabels;
  protected readonly date = formatDate;

  protected readonly view = signal<AiLabelsOverview | null>(null);
  protected readonly error = signal<CommandError | null>(null);
  /** What the last action did, announced to screen readers. */
  protected readonly notice = signal('');
  protected readonly working = signal<'send' | 'evaluate' | 'other' | null>(null);
  protected readonly confirming = signal<'send' | 'undo' | 'evaluate' | null>(null);
  protected readonly shown = signal(PAGE);
  protected readonly evaluation = signal<AiEvaluation | null>(null);

  private readonly categories = signal<CategoryOption[]>([]);
  /** Categories chosen in the review list, by proposal id. */
  private readonly chosen = signal<Record<number, number>>({});
  private readonly reviewTitle = viewChild<ElementRef<HTMLElement>>('reviewTitle');

  protected readonly visible = computed(() => this.view()?.proposals.slice(0, this.shown()) ?? []);
  protected readonly options = computed(() => ({
    in: this.optionsOf('income'),
    out: this.optionsOf('expense'),
  }));

  constructor() {
    // Again whenever the switches, the key or the pause change in the card above.
    effect(() => {
      this.service.statusTick();
      untracked(() => {
        this.confirming.set(null);
        void this.load();
      });
    });
  }

  protected categoryOf(p: AiProposal): number {
    return this.chosen()[p.id] ?? p.category_id;
  }

  protected choose(p: AiProposal, event: Event): void {
    const id = Number((event.target as HTMLSelectElement).value);
    this.chosen.update((all) => ({ ...all, [p.id]: id }));
  }

  protected send(): Promise<void> {
    const merchants = this.view()?.merchants ?? 0;
    return this.run('send', async () => {
      const r = await this.service.suggestLabels(merchants);
      this.notice.set(
        r.stopped ? `${this.a.done(r)} ${this.a.stopped(r.stopped)}` : this.a.done(r),
      );
    });
  }

  protected save(p: AiProposal): Promise<void> {
    const category = this.categoryOf(p);
    return this.run('other', async () => {
      const moved = await (category === p.category_id
        ? this.service.decideLabel(p.id, 'accept', null)
        : this.service.decideLabel(p.id, 'change', category));
      this.notice.set(this.a.saved(moved));
      this.reviewTitle()?.nativeElement.focus();
    });
  }

  protected reject(p: AiProposal): Promise<void> {
    return this.run('other', async () => {
      await this.service.decideLabel(p.id, 'reject', null);
      this.notice.set(this.a.rejected);
      this.reviewTitle()?.nativeElement.focus();
    });
  }

  protected undo(): Promise<void> {
    return this.run('other', async () => {
      const r = await this.service.undoLabels();
      this.notice.set(this.a.undone(r.movements));
    });
  }

  protected evaluate(): Promise<void> {
    return this.run('evaluate', async () => {
      this.evaluation.set(await this.service.evaluateLabels());
    });
  }

  protected more(): void {
    this.shown.update((n) => n + PAGE);
  }

  private optionsOf(kind: 'income' | 'expense'): Option[] {
    const all = this.categories().filter((c) => c.kind === kind);
    const names = new Map(all.map((c) => [c.id, c.name]));
    return all.map((c) => {
      const parent = c.parentId === null ? undefined : names.get(c.parentId);
      return { id: c.id, label: parent ? `${parent} / ${c.name}` : c.name };
    });
  }

  private async run(kind: 'send' | 'evaluate' | 'other', action: () => Promise<void>): Promise<void> {
    this.confirming.set(null);
    this.error.set(null);
    this.notice.set('');
    this.working.set(kind);
    try {
      await action();
    } catch (e) {
      this.error.set(toCommandError(e));
    }
    await this.load();
    this.working.set(null);
    // The card above shows the spending, and a failure can leave AI paused.
    if (kind !== 'other') this.service.usageTick.update((n) => n + 1);
  }

  private async load(): Promise<void> {
    try {
      const [view, categories] = await Promise.all([
        this.service.labelsOverview(),
        this.ledger.categories(),
      ]);
      this.categories.set(categories);
      this.view.set(view);
    } catch (e) {
      this.error.set(toCommandError(e));
    }
  }
}
