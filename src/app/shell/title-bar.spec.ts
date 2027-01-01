import { TestBed } from '@angular/core/testing';
import { WINDOW_CONTROLS } from '../core/tauri';
import { TitleBar } from './title-bar';

describe('TitleBar', () => {
  it('drives the window and follows its maximized state', async () => {
    const calls: string[] = [];
    let maximized = false;
    TestBed.configureTestingModule({
      imports: [TitleBar],
      providers: [
        {
          provide: WINDOW_CONTROLS,
          useValue: {
            minimize: async () => void calls.push('minimize'),
            toggleMaximize: async () => void calls.push('toggleMaximize'),
            close: async () => void calls.push('close'),
            isMaximized: async () => maximized,
          },
        },
      ],
    });
    const fixture = TestBed.createComponent(TitleBar);
    await fixture.whenStable();
    const el = fixture.nativeElement as HTMLElement;
    const labels = () => Array.from(el.querySelectorAll('button')).map((b) => b.getAttribute('aria-label'));
    expect(el.querySelector('header')?.hasAttribute('data-tauri-drag-region')).toBe(true);
    expect(labels()).toEqual(['Minimizar', 'Maximizar', 'Cerrar']);

    el.querySelectorAll('button').forEach((b) => b.click());
    expect(calls).toEqual(['minimize', 'toggleMaximize', 'close']);

    maximized = true;
    window.dispatchEvent(new Event('resize'));
    await new Promise((resolve) => setTimeout(resolve));
    await fixture.whenStable();
    expect(labels()).toEqual(['Minimizar', 'Restaurar', 'Cerrar']);
  });
});
