import { Component, ElementRef, OnInit, computed, inject, signal, viewChild } from '@angular/core';
import { toSignal } from '@angular/core/rxjs-interop';
import { NavigationEnd, Router, RouterLink, RouterLinkActive, RouterOutlet } from '@angular/router';
import { distinctUntilChanged, filter, map, tap } from 'rxjs';
import { AppInfo, AppInfoService } from './core/app-info.service';
import { AppModeService } from './core/app-mode.service';
import { STRINGS } from './core/strings';
import { Recovery } from './recovery/recovery';
import { TitleBar } from './shell/title-bar';

interface Section {
  label: string;
  path: string;
  /** Path data of a 16px outline icon. */
  icon: string;
  /** Pages shown as a segmented control at the top of the section. */
  children: readonly { label: string; path: string }[];
}

const SECTIONS: readonly Section[] = [
  { label: STRINGS.nav.summary, path: '/resumen', icon: 'M2.5 13.5V8M6.2 13.5V3M9.8 13.5V6.5M13.5 13.5v-3', children: [] },
  {
    label: STRINGS.nav.transactions,
    path: '/movimientos',
    icon: 'M2.5 5.5h10M10 3l2.5 2.5L10 8M13.5 10.5h-10M6 8l-2.5 2.5L6 13',
    children: [
      { label: STRINGS.nav.transactionList, path: '/movimientos' },
      { label: STRINGS.nav.categories, path: '/categorias' },
      { label: STRINGS.nav.rules, path: '/reglas' },
    ],
  },
  { label: STRINGS.nav.budgets, path: '/presupuestos', icon: 'M8 2a6 6 0 1 0 6 6H8zM10.5 2.5a6 6 0 0 1 3 3h-3z', children: [] },
  {
    label: STRINGS.nav.accounts,
    path: '/cuentas',
    icon: 'M2 6.2L8 2.5l6 3.7zM3.5 6.5v5M6.5 6.5v5M9.5 6.5v5M12.5 6.5v5M2 13.5h12',
    children: [
      { label: STRINGS.nav.bank, path: '/cuentas' },
      { label: STRINGS.nav.import, path: '/importar' },
    ],
  },
  { label: STRINGS.nav.settings, path: '/ajustes', icon: 'M8 5.7a2.3 2.3 0 1 1 0 4.6 2.3 2.3 0 0 1 0-4.6M8 1.8v1.7M8 12.5v1.7M1.8 8h1.7M12.5 8h1.7M3.6 3.6l1.2 1.2M11.2 11.2l1.2 1.2M12.4 3.6l-1.2 1.2M4.8 11.2l-1.2 1.2', children: [] },
];

@Component({
  selector: 'app-root',
  imports: [RouterOutlet, RouterLink, RouterLinkActive, Recovery, TitleBar],
  templateUrl: './app.html',
  styleUrl: './app.css',
})
export class App implements OnInit {
  private readonly appInfoService = inject(AppInfoService);

  protected readonly t = STRINGS;
  protected readonly sections = SECTIONS;
  private readonly router = inject(Router);
  private readonly scroller = viewChild<ElementRef<HTMLElement>>('scroller');
  private readonly path = toSignal(
    this.router.events.pipe(
      filter((e) => e instanceof NavigationEnd),
      map((e) => e.urlAfterRedirects.split(/[?#]/)[0]),
      distinctUntilChanged(),
      tap(() => {
        const el = this.scroller()?.nativeElement;
        if (el) el.scrollTop = 0;
      }),
    ),
    { initialValue: '/resumen' },
  );
  /** Tab the current route belongs to. */
  protected readonly section = computed(
    () => SECTIONS.find((s) => s.path === this.path() || s.children.some((c) => c.path === this.path())) ?? SECTIONS[0],
  );
  protected readonly appMode = inject(AppModeService);
  protected readonly info = signal<AppInfo | null>(null);
  protected readonly infoError = signal(false);

  ngOnInit(): void {
    void this.appMode.load();
    this.appInfoService
      .get()
      .then((i) => this.info.set(i))
      .catch(() => this.infoError.set(true));
  }
}
