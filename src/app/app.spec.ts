import { TestBed } from '@angular/core/testing';
import { Router, provideRouter } from '@angular/router';
import { App } from './app';
import { AppInfoService } from './core/app-info.service';
import { TAURI_INVOKE } from './core/tauri';
import { routes } from './app.routes';

describe('App', () => {
  beforeEach(async () => {
    await TestBed.configureTestingModule({
      imports: [App],
      providers: [
        provideRouter(routes),
        { provide: AppInfoService, useValue: { get: async () => ({ name: 'Pocket Ledger', version: '9.9.9' }) } },
        {
          provide: TAURI_INVOKE,
          useValue: async (command: string) => {
            if (command === 'app_mode') return { mode: 'ready', reason: null };
            throw new Error(`unexpected ${command}`);
          },
        },
      ],
    }).compileComponents();
  });

  it('renders the tabs, the sub-tabs of a section and the app info', async () => {
    const fixture = TestBed.createComponent(App);
    await fixture.whenStable();
    fixture.detectChanges();
    const el = fixture.nativeElement as HTMLElement;
    const labels = (sel: string) => Array.from(el.querySelectorAll(sel)).map((a) => a.textContent?.trim());
    expect(labels('.tabbar a')).toEqual(['Resumen', 'Movimientos', 'Presupuestos', 'Cuentas', 'Ajustes']);
    expect(el.querySelector('.subtabs')).toBeNull();

    const router = TestBed.inject(Router);
    await router.navigateByUrl('/reglas');
    await fixture.whenStable();
    expect(labels('.subtabs a')).toEqual(['Lista', 'Categorías', 'Reglas']);
    expect(labels('.tabbar a.active')).toEqual(['Movimientos']);

    await router.navigateByUrl('/ajustes');
    await fixture.whenStable();
    expect(el.querySelector('.app-info')?.textContent).toContain('9.9.9');
  });
});
