---
title: Phase A decisions
---

# Phase A decisions (audit fixes)

Approved by the owner on 2027-01-01, from the logic audit (findings F1-F10). Schema changes are in migration `0005`. These rules replace the ones in earlier phase documents where they differ.

## Rules to categories (F1, F8)

- A rule, learned or created, only points to an **income or expense** category. Marking a movement by hand as "Transferencias internas" or "Sin categoría" applies to that movement only. One exception remains from phase 7: deleting a category and moving it to "Sin categoría" still repoints its rules there (that hides nothing from the totals).
- Rules that already pointed elsewhere, **learned or manual** (the old "crear regla" accepted any category), are kept but **suspended** (`rules.needs_review`) until the owner decides in Reglas. Payments they had already hidden **stay hidden until the owner reviews the rule**. **Conservar** makes the rule apply again, including to uncategorized rows received meanwhile. **Eliminar** (or editing it into a valid rule) takes the category back from the rows it set, so they count again. Rows the owner categorized by hand are never touched.

## Pending movements (F2, F3)

- When the bank stops reporting a pending row and nobody edited it, it is deleted (as before).
- If the owner set a category, note or tag on it, those move to the booked row that replaced it, when that is unambiguous: same merchant key, currency and direction, within 5 days, stored after the pending row, without edits of its own, and claimed by no other vanished pending row. The amount may differ.
- Otherwise the row stays, marked **stale** (`transactions.stale_at`): visible in Movimientos, left out of every total. It counts again if the bank reports it again.
- The sync window starts at the oldest live pending row of the account, never more than **90 days** back. Anything older that the bank does not report is treated as gone.

## Internal transfers (F4, F5, F6; replaces the phase 3 matching rule)

- Candidates are the same as in phase 3 (opposite amounts, two own accounts, ±2 days).
- A pair is **linked automatically only with text evidence**: either side says `TRASPASO`, "entre cuentas", "cuenta propia" or "transferencia interna"; or both sides say `TRANSFERENCIA`/`TRANSF`; or a transfer text names the other account's last digits; or the owner had already marked a side as internal transfer. A `BIZUM` text is never evidence.
- Other matching pairs are **suggestions** in Movimientos. The owner confirms them or says they are not a transfer.
- Unlinking, rejecting a suggestion, or moving one side to another category is remembered (`transfer_rejections`): the pair is not linked or proposed again.
- If the bank changes the amount, currency or booking date of a linked row, the link is broken and matching runs again.
- Pairs linked before this change are not revisited.

## Group spend without a budget (F7; changes a phase 7 rule)

A budget on a subcategory does not cover what sits directly on its group: that spend appears in "Gasto sin presupuesto" as "Directo en el grupo" (no "Añadir", because a group and its subcategories cannot both have a budget).

## Refunds (F9; replaces the phase 6 sign rule)

A **positive amount in an expense category reduces expense** and is not income, in Resumen, the comparison period, the 12-month chart, Movimientos totals, the savings rate and Presupuestos. Other positive amounts (income categories and uncategorized) are income; negative amounts are expense. A month's expense can be negative; the category breakdown of Resumen only lists categories with a positive net spend, so in that case its sum differs from the headline expense.

## Balance history (F10)

`balance_history` keeps one bank balance per account and day of sync (the last of the day). Migration 0005 seeds it with the balance already stored.
