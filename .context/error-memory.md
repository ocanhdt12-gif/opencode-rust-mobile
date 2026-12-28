# Error Memory

## Purpose
Log errors encountered during development to prevent repeating the same mistakes.

## Format

```markdown
### Error {N}
- **Date:** YYYY-MM-DD
- **Task:** layer-{N}/task-{NN}
- **Error:** {Error message or description}
- **Root Cause:** {Why it happened}
- **Fix:** {How it was resolved}
- **Class:** {missing-test | logic | api-contract | authz-tenant | data-migration | lint-format | docs-spec | scope | perf | other}
- **Count:** {1 + số lần lỗi này lặp lại; Count ≥ 2 → thành Standing Rule}
- **Pattern:** {General lesson — applies to future tasks}
- **Prevention:** {How to avoid this in the future}
```

## Standing Rules

_Chưa có rule nào._ Rule được thêm khi một lỗi lặp lại (`Count ≥ 2`, xem `.agent/loop.md` §Học từ review). Builder đọc mục này trước khi code và tự kiểm diff theo từng rule trước khi bàn giao. Giữ ≤ 15 dòng, mỗi rule 1 câu.

> Bản cũ của template kèm 3 rule viết cho Node (`res.json()`, `ok()/fail()`, parse phía client). Chúng không áp dụng cho dự án Rust nên đã bỏ; nếu dự án có quy ước tương đương thì để lỗi thật sinh ra rule.

## Entries

_Errors encountered during this project will be logged below._
