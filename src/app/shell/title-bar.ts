import { ChangeDetectionStrategy, Component, OnInit, computed, inject, signal } from '@angular/core';
import { STRINGS } from '../core/strings';
import { WINDOW_CONTROLS } from '../core/tauri';

/**
 * Replaces the native title bar (`decorations: false` in tauri.conf.json).
 * Dragging and double-click to maximize come from `data-tauri-drag-region`.
 */
@Component({
  selector: 'app-title-bar',
  changeDetection: ChangeDetectionStrategy.OnPush,
  templateUrl: './title-bar.html',
  styleUrl: './title-bar.css',
  host: {
    '(window:resize)': 'refreshMaximized()',
    '(window:focus)': 'focused.set(true)',
    '(window:blur)': 'focused.set(false)',
  },
})
export class TitleBar implements OnInit {
  private readonly controls = inject(WINDOW_CONTROLS);

  protected readonly t = STRINGS;
  protected readonly maximizeIcon = 'M3 1.5h4A1.5 1.5 0 0 1 8.5 3v4A1.5 1.5 0 0 1 7 8.5H3A1.5 1.5 0 0 1 1.5 7V3A1.5 1.5 0 0 1 3 1.5z';
  protected readonly restoreIcon =
    'M2.2 3.5h3.1a1.2 1.2 0 0 1 1.2 1.2v3.1A1.2 1.2 0 0 1 5.3 9H2.2A1.2 1.2 0 0 1 1 7.8V4.7a1.2 1.2 0 0 1 1.2-1.2zM3.7 1h3.8A1.5 1.5 0 0 1 9 2.5v3.8';
  protected readonly focused = signal(true);
  protected readonly maximized = signal(false);
  protected readonly maximizeLabel = computed(() => (this.maximized() ? STRINGS.shell.restore : STRINGS.shell.maximize));

  ngOnInit(): void {
    void this.refreshMaximized();
  }

  protected async refreshMaximized(): Promise<void> {
    try {
      this.maximized.set(await this.controls.isMaximized());
    } catch {
      // Outside the desktop shell there is no native window.
    }
  }

  protected async run(action: 'minimize' | 'toggleMaximize' | 'close'): Promise<void> {
    try {
      await this.controls[action]();
    } catch (error) {
      console.error(`Window action "${action}" failed`, error);
    }
  }
}
