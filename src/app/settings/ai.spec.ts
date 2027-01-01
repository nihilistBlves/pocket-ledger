import { TestBed } from '@angular/core/testing';
import { TAURI_INVOKE } from '../core/tauri';
import { Ai, formatMicroUsd } from './ai';
import { AiStatus } from './ai.service';

const IDS = [
  'categorization',
  'recurring',
  'forecast',
  'weekly_brief',
  'monthly_analysis',
  'recommendations',
  'chat',
];

const OFF: AiStatus = {
  enabled: false,
  consent_version: 2,
  key_configured: false,
  paused: null,
  month: '2027-01',
  spent_microusd: 0,
  other_microusd: 0,
  notice_microusd: 10_000_000,
  stop_microusd: 12_000_000,
  features: IDS.map((id) => ({ id, available: id === 'categorization', enabled: false, spent_microusd: 0 })),
};

describe('Ai settings', () => {
  let calls: { command: string; args?: Record<string, unknown> }[];
  let status: AiStatus;
  let failOn: string | null;

  async function settle(fixture: { whenStable(): Promise<unknown>; detectChanges(): void }) {
    await fixture.whenStable();
    fixture.detectChanges();
  }

  async function render() {
    const fixture = TestBed.createComponent(Ai);
    await settle(fixture);
    const el = fixture.nativeElement as HTMLElement;
    const button = (text: string) =>
      Array.from(el.querySelectorAll('button')).find((b) => b.textContent?.trim() === text);
    return { fixture, el, button };
  }

  beforeEach(() => {
    calls = [];
    status = OFF;
    failOn = null;
    TestBed.configureTestingModule({
      providers: [
        {
          provide: TAURI_INVOKE,
          useValue: async (command: string, args?: Record<string, unknown>) => {
            calls.push({ command, args });
            if (command === failOn) throw { code: 'ai_no_credit', message: 'No queda crédito.' };
            switch (command) {
              case 'ai_status':
                return status;
              case 'ai_save_key':
                status = { ...status, key_configured: true };
                return status;
              case 'ai_delete_key':
                status = { ...status, key_configured: false };
                return status;
              case 'ai_set_enabled':
                status = { ...status, enabled: args!['enabled'] as boolean };
                return status;
              case 'ai_check_key':
                return status;
              case 'ai_preview':
                return [
                  {
                    feature: 'categorization',
                    model: 'claude-haiku-5-5',
                    original: ['COMPRA TIENDA INVENTADA · −1,00 €'],
                    request: '{ "messages": [] }',
                  },
                ];
              default:
                throw new Error(`unexpected ${command}`);
            }
          },
        },
      ],
    });
  });

  it('marks the features the app does not have yet', async () => {
    const { el } = await render();
    expect(el.querySelector<HTMLInputElement>('[data-test="enable"]')!.checked).toBe(false);
    const features = Array.from(el.querySelectorAll<HTMLInputElement>('.features input'));
    expect(features.length).toBe(7);
    expect(features.every((box) => box.disabled && !box.checked)).toBe(true);
    expect(el.querySelectorAll('.features small').length).toBe(6);
  });

  it('saves the pasted key and removes it from the page', async () => {
    const { fixture, el } = await render();
    const input = el.querySelector<HTMLInputElement>('#ai-key')!;
    expect(input.type).toBe('password');
    input.value = 'sk-ant-fake-key-for-tests-only';
    input.dispatchEvent(new Event('input'));
    el.querySelector('form')!.dispatchEvent(new Event('submit'));
    await settle(fixture);
    expect(calls.at(-1)).toEqual({
      command: 'ai_save_key',
      args: { key: 'sk-ant-fake-key-for-tests-only' },
    });
    expect(el.querySelector('#ai-key')).toBeNull();
    expect(el.innerHTML).not.toContain('sk-ant-fake');
  });

  it('asks before deleting the key', async () => {
    status = { ...OFF, key_configured: true };
    const { fixture, button } = await render();
    button('Borrar clave')!.click();
    await settle(fixture);
    expect(calls.some((c) => c.command === 'ai_delete_key')).toBe(false);
    button('Sí, borrar')!.click();
    await settle(fixture);
    expect(calls.at(-1)!.command).toBe('ai_delete_key');
  });

  it('only allows checking the key with AI on', async () => {
    status = { ...OFF, key_configured: true };
    const { fixture, el, button } = await render();
    expect(button('Comprobar')!.disabled).toBe(true);
    el.querySelector<HTMLInputElement>('[data-test="enable"]')!.click();
    await settle(fixture);
    expect(calls.at(-1)).toEqual({
      command: 'ai_set_enabled',
      args: { enabled: true, consentVersion: 2 },
    });
    button('Comprobar')!.click();
    await settle(fixture);
    expect(el.querySelector('[data-test="checked"]')!.textContent).toContain('funciona');
  });

  it('shows the error and reads the status again when a check fails', async () => {
    status = { ...OFF, enabled: true, key_configured: true };
    const { fixture, el, button } = await render();
    failOn = 'ai_check_key';
    status = { ...status, paused: 'no_credit' };
    button('Comprobar')!.click();
    await settle(fixture);
    expect(el.querySelector('[role="alert"]')!.textContent).toContain('No queda crédito.');
    expect(el.querySelector('[data-test="paused"]')!.textContent).toContain('en pausa');
  });

  it('shows the spending against the limits', async () => {
    status = { ...OFF, spent_microusd: 10_500_000, other_microusd: 10_500_000 };
    const { el } = await render();
    expect(el.querySelector('[data-test="spent"]')!.textContent).toContain('10,50');
    expect(el.querySelector('[data-test="over-notice"]')).not.toBeNull();
    expect(el.querySelector('[role="progressbar"]')!.getAttribute('aria-valuenow')).toBe('88');
    expect(el.textContent).toContain('Console');
  });

  it('shows the preview of what would be sent', async () => {
    const { fixture, el, button } = await render();
    button('Ver lo que se envía')!.click();
    await settle(fixture);
    const preview = el.querySelector('[data-test="preview"]')!;
    expect(preview.textContent).toContain('datos inventados');
    expect(preview.querySelector('pre')!.getAttribute('tabindex')).toBe('0');
  });

  it('says that an unknown name in a card payment is sent', async () => {
    const { el } = await render();
    expect(el.textContent).toContain('se toma por el de una tienda y se envía');
  });

  it('never shows a small cost as zero', () => {
    expect(formatMicroUsd(1)).toContain('0,01');
    expect(formatMicroUsd(0)).toContain('0,00');
  });
});
