import { Injectable, inject } from '@angular/core';
import { TAURI_INVOKE } from '../core/tauri';

export interface AiFeature {
  id: string;
  /** Whether the app has the feature yet. */
  available: boolean;
  enabled: boolean;
  spent_microusd: number;
}

/** The API key never comes back: only whether one is stored. */
export interface AiStatus {
  enabled: boolean;
  consent_version: number;
  key_configured: boolean;
  paused: 'invalid_key' | 'no_credit' | null;
  /** `YYYY-MM`, UTC. */
  month: string;
  /** Millionths of a US dollar, as the other amounts here. */
  spent_microusd: number;
  other_microusd: number;
  notice_microusd: number;
  stop_microusd: number;
  features: AiFeature[];
}

export interface AiPreview {
  feature: string;
  model: string;
  original: string[];
  request: string;
}

/** Thin wrapper over the `ai_*` Tauri commands. */
@Injectable({ providedIn: 'root' })
export class AiService {
  private readonly invoke = inject(TAURI_INVOKE);

  status(): Promise<AiStatus> {
    return this.invoke<AiStatus>('ai_status');
  }

  preview(): Promise<AiPreview[]> {
    return this.invoke<AiPreview[]>('ai_preview');
  }

  setEnabled(enabled: boolean, consentVersion: number): Promise<AiStatus> {
    return this.invoke<AiStatus>('ai_set_enabled', { enabled, consentVersion });
  }

  setFeature(feature: string, enabled: boolean): Promise<AiStatus> {
    return this.invoke<AiStatus>('ai_set_feature', { feature, enabled });
  }

  saveKey(key: string): Promise<AiStatus> {
    return this.invoke<AiStatus>('ai_save_key', { key });
  }

  deleteKey(): Promise<AiStatus> {
    return this.invoke<AiStatus>('ai_delete_key');
  }

  checkKey(): Promise<AiStatus> {
    return this.invoke<AiStatus>('ai_check_key');
  }
}
