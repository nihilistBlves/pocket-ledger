import { TestBed } from '@angular/core/testing';
import { fakeBackend } from '../ledger/testing';
import { AiLabels } from './ai-labels';
import { AiLabelsOverview, AiProposal, AiService } from './ai.service';

const CATEGORIES = [
  { id: 1, parentId: null, key: 'food', name: 'Alimentación', kind: 'expense', color: null },
  { id: 2, parentId: 1, key: 'food.cafes', name: 'Cafés', kind: 'expense', color: null },
  { id: 3, parentId: null, key: 'income', name: 'Ingresos', kind: 'income', color: null },
  { id: 4, parentId: null, key: 'uncategorized', name: 'Sin categoría', kind: 'system', color: null },
];

const proposal = (id: number): AiProposal => ({
  id,
  name: `Tienda ${id}`,
  description: `COMPRA TIENDA INVENTADA ${id}`,
  counterparty: null,
  direction: 'out',
  movements: 2,
  last_date: '2027-01-02',
  category_id: 2,
  confidence: 75,
});

const READY: AiLabelsOverview = {
  state: 'ready',
  merchants: 57,
  requests: 2,
  proposals: [],
  applied_rules: 0,
  applied_movements: 0,
  evaluation_movements: 150,
  evaluation_merchants: 60,
};

describe('Ai labels', () => {
  let view: AiLabelsOverview;
  let fail: boolean;

  async function render() {
    const backend = fakeBackend({
      ai_labels_overview: () => view,
      ledger_categories: () => CATEGORIES,
      ai_labels_suggest: () => {
        if (fail) throw { code: 'ai_offline', message: 'Sin conexión.' };
        return { asked: 57, applied: 30, proposed: 10, left: 17, discarded: 0, movements: 90, stopped: null };
      },
      ai_label_decide: () => 2,
      ai_labels_undo: () => ({ rules: 1, movements: 3 }),
      ai_labels_evaluate: () => ({
        movements: 150,
        merchants: 60,
        apply_min_confidence: 90,
        rows: [{ min_confidence: 90, movements: 100, right: 93 }],
      }),
    });
    TestBed.configureTestingModule({ providers: backend.providers });
    const fixture = TestBed.createComponent(AiLabels);
    const settle = async () => {
      for (let i = 0; i < 3; i++) {
        await fixture.whenStable();
        fixture.detectChanges();
      }
    };
    await settle();
    const el = fixture.nativeElement as HTMLElement;
    const click = async (text: string) => {
      Array.from(el.querySelectorAll('button'))
        .find((b) => b.textContent?.trim() === text)!
        .click();
      await settle();
    };
    const text = (test: string) => el.querySelector(`[data-test="${test}"]`)?.textContent ?? '';
    return { backend, el, click, text, settle };
  }

  beforeEach(() => {
    view = READY;
    fail = false;
  });

  it('sends nothing until the owner has seen how many merchants go', async () => {
    const { backend, click, text } = await render();
    expect(text('state')).toContain('57 comercios');
    await click('Pedir sugerencias');
    expect(text('send-question')).toContain('57 comercios');
    expect(text('send-question')).toContain('2 peticiones');
    expect(backend.of('ai_labels_suggest')).toEqual([]);
    await click('Enviar');
    expect(backend.of('ai_labels_suggest')[0].args).toEqual({ maxMerchants: 57 });
    expect(text('notice')).toContain('Aplicadas: 30 (90 movimientos)');
  });

  it('explains every state in which nothing can be sent', async () => {
    for (const [state, expected] of [
      ['off', 'desactivada'],
      ['feature_off', 'Categorías sugeridas'],
      ['no_key', 'Falta la clave'],
      ['invalid_key', 'no acepta la clave'],
      ['no_credit', 'no queda crédito'],
      ['limit', 'Límite de gasto'],
    ] as const) {
      view = { ...READY, state };
      const { el, text } = await render();
      expect(text('state')).toContain(expected);
      expect(el.textContent).not.toContain('Pedir sugerencias');
      TestBed.resetTestingModule();
    }
    view = { ...READY, merchants: 0, requests: 0 };
    expect((await render()).text('state')).toContain('No hay comercios nuevos');
  });

  it('shows a connection error', async () => {
    fail = true;
    const { el, click } = await render();
    await click('Pedir sugerencias');
    await click('Enviar');
    expect(el.querySelector('[role="alert"]')!.textContent).toContain('Sin conexión.');
  });

  it('accepts, changes and rejects proposals', async () => {
    view = { ...READY, proposals: [proposal(7)] };
    const { backend, el, click, settle } = await render();
    const select = el.querySelector('select')!;
    // Only expense categories for money going out.
    expect(Array.from(select.options).map((o) => o.label)).toEqual(['Alimentación', 'Alimentación / Cafés']);
    expect(select.value).toBe('2');
    await click('Aceptar');
    select.value = '1';
    select.dispatchEvent(new Event('change'));
    await settle();
    await click('Guardar cambio');
    await click('Rechazar');
    expect(backend.of('ai_label_decide').map((c) => c.args)).toEqual([
      { id: 7, action: 'accept', categoryId: null },
      { id: 7, action: 'change', categoryId: 1 },
      { id: 7, action: 'reject', categoryId: null },
    ]);
  });

  it('shows long review lists in parts', async () => {
    view = { ...READY, proposals: Array.from({ length: 12 }, (_, i) => proposal(i + 1)) };
    const { el, click } = await render();
    const rows = () => el.querySelectorAll('[data-test="proposal"]').length;
    expect(rows()).toBe(10);
    await click('Ver más');
    expect(rows()).toBe(12);
  });

  it('asks before undoing, also with AI off', async () => {
    view = { ...READY, state: 'off', applied_rules: 1, applied_movements: 3 };
    const { backend, click, text } = await render();
    await click('Deshacer todas');
    expect(backend.of('ai_labels_undo')).toEqual([]);
    await click('Sí, quitar');
    expect(backend.of('ai_labels_undo').length).toBe(1);
    expect(text('notice')).toContain('3 movimientos');
  });

  it('measures the accuracy only after confirming', async () => {
    const { backend, click, text } = await render();
    await click('Medir');
    expect(backend.of('ai_labels_evaluate')).toEqual([]);
    await click('Enviar');
    expect(text('evaluation')).toContain('93 (93 %)');
  });

  it('reads the state again when the switches change', async () => {
    view = { ...READY, state: 'off' };
    const { settle, text } = await render();
    view = READY;
    TestBed.inject(AiService).statusTick.update((n) => n + 1);
    await settle();
    expect(text('state')).toContain('57 comercios');
  });
});
