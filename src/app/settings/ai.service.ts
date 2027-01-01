import { Injectable, inject, signal } from '@angular/core';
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

/** A label that waits for the owner. */
export interface AiProposal {
  id: number;
  /** Written by Claude: always shown as plain text. */
  name: string | null;
  description: string;
  counterparty: string | null;
  direction: 'in' | 'out';
  movements: number;
  last_date: string;
  category_id: number;
  confidence: number;
}

export interface AiLabelsOverview {
  state: 'ready' | 'off' | 'feature_off' | 'no_key' | 'invalid_key' | 'no_credit' | 'limit';
  merchants: number;
  requests: number;
  proposals: AiProposal[];
  applied_rules: number;
  applied_movements: number;
  evaluation_movements: number;
  evaluation_merchants: number;
}

export interface AiSuggestResult {
  asked: number;
  applied: number;
  proposed: number;
  left: number;
  discarded: number;
  movements: number;
  /** Why it stopped half way, ready to show. */
  stopped: string | null;
}

export interface AiEvaluation {
  movements: number;
  merchants: number;
  apply_min_confidence: number;
  rows: { min_confidence: number; movements: number; right: number }[];
}

/** Thin wrapper over the `ai_*` Tauri commands. */
@Injectable({ providedIn: 'root' })
export class AiService {
  private readonly invoke = inject(TAURI_INVOKE);

  /** Changes when the switches, the key or the pause may have changed. */
  readonly statusTick = signal(0);
  /** Changes when a feature has spent something. */
  readonly usageTick = signal(0);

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

  labelsOverview(): Promise<AiLabelsOverview> {
    return this.invoke<AiLabelsOverview>('ai_labels_overview');
  }

  /** `maxMerchants` is the number shown before sending. */
  suggestLabels(maxMerchants: number): Promise<AiSuggestResult> {
    return this.invoke<AiSuggestResult>('ai_labels_suggest', { maxMerchants });
  }

  /** Returns how many movements got the category. */
  decideLabel(
    id: number,
    action: 'accept' | 'change' | 'reject',
    categoryId: number | null,
  ): Promise<number> {
    return this.invoke<number>('ai_label_decide', { id, action, categoryId });
  }

  undoLabels(): Promise<{ rules: number; movements: number }> {
    return this.invoke<{ rules: number; movements: number }>('ai_labels_undo');
  }

  evaluateLabels(): Promise<AiEvaluation> {
    return this.invoke<AiEvaluation>('ai_labels_evaluate');
  }
}
