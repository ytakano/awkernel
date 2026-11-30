# Awkernel Cortex-M55 (QEMU mps3-an547) 対応計画（草案）

- 作成日: 2026-11-30
- 状態: 草案（議論用）
- 対象: QEMU `mps3-an547`（Arm MPS3 + AN547 FPGA image / Corstone-300 相当, Cortex-M55 シングルコア）
- 手元環境: QEMU 8.2.2 に `mps3-an547` あり。Rust ターゲット `thumbv8m.main-none-eabihf` は未インストール。

---

## 0. 進捗（2026-11-30, ブランチ `feat/cortex-m55`）

QEMU `mps3-an547` で Cortex-M55 上の awkernel が起動し、シェル、sleep、EDF（`test_dag`）、PrioritizedFIFO/RR によるプリエンプション、FP レジスタの保持（`test_fp_preemption`）、PSPLIM によるスタックオーバーフロー検出が動作する。`make qemu-mps3-an547 RELEASE=1` で起動。

コミット（`git log main..feat/cortex-m55`）:
1. `NUM_MAX_CPU` の環境変数化（Phase 1 PR1）
2. ワーカ CPU の定義の一元化（Phase 1 PR2、挙動変更なし）
3. x86 のプリエンプション IPI ハンドラの EOI 漏れ修正（別件のバグ）
4. シングルコア動作（Phase 1 PR3）。x86_64 / aarch64_virt の `-smp 1`/`-smp 4`、std の `AWKERNEL_NUM_CPU=1` で確認
5. 32bit ターゲットでタスク優先度が 24bit を超えると panic する問題の修正（EDF の絶対デッドラインで約 16 秒後に発生。rv32 にも影響）
6. Cortex-M55 対応本体（Phase 2〜4）
7. PSPLIM によるスタックオーバーフロー検出（Phase 4）
8. `test_fp_preemption` の追加
9. README / CI の更新
10. PendSV で偽フレームを積む前のスタック下限チェック
11. 本計画書
12. `test_rr_dispatch_quantum`（RR クォンタムのディスパッチ点アームの専用テスト）
13. QEMU スモークテストの CI 化（`scripts/qemu_smoke_armv8m.sh`）
14. キック抑止策 2・3（計測結果は §7）
15. シングルコアの時刻管理と PendSV トランポリンの SPIN モデル
16. `no_preempt` の no_std ビルド修正
17. UART 受信割り込み
18. ボード別のメモリサイズ設定
19. mdbook の解説
20. panic を再投入した際の `unreachable!()` の修正（`Task::enqueue`）
21. ARM EHABI アンワインダ（`ehabi_unwind`）と panic の unwind 対応（Phase 6）
22. 捕捉された panic の後にタスクが Panicked のまま残る不具合の修正（§8.1）

**未実施（次の作業候補）**
- 実機（または FVP）でのサイクル数計測（QEMU TCG はサイクル精度がない。§7）。
- x86_64 で、プールのスレッド上のタスクの panic のバックトレース中に制御がスタック上へ飛ぶ問題（§8.2。Cortex-M55 計画の範囲外、x86 の既存の問題）。
- `ehabi_unwind` を `unwinding` クレートへ upstream するか（fork・PR の作成は外部への公開になるので未実施。判断待ち）。

---

## 1. ゴール / 非ゴール

### ゴール
1. `make armv8m` 相当で Cortex-M55 向けカーネルがビルドでき、`make qemu-mps3-an547` で起動し UART にログが出る。
2. `userland::main()`（awkernel_services, shell 等の一部）が **シングルコア** 上で async タスクとして動く。
3. タイマ（sleep）、割り込み、プリエンプション（スレッドベース）が動作する。
4. 既存アーキ（x86_64 / AArch64 / RV / std）の挙動を変えない。シングルコア対応は共通コードの改修として行い、std ビルドでもテスト可能にする。
5. **【決定】全アーキで 1 CPU 動作をサポートする**（x86_64 / AArch64 の QEMU `-smp 1`、std の 1 CPU 起動を含む）。
6. **【決定】`NUM_MAX_CPU` をコンパイル時に設定可能にし**、小容量 SRAM の実機でも per-CPU 固定長配列が収まるようにする。

### 非ゴール（初期段階）
- 実機（Corstone-300 FVP, Alif Ensemble 等）対応
- TrustZone の Non-secure 側での実行（初期は Secure 側でそのまま動かす）
- MPU によるメモリ保護
- ネットワーク（smoltcp）、PCIe、ストレージ等のドライバ
- ARM EHABI によるスタック巻き戻し（Phase 2〜4 は panic=abort。unwind 対応は Phase 6 で実施）

---

## 2. 現状調査で判明した論点

| # | 論点 | 現状 | 影響 |
|---|------|------|------|
| A | **CPU 数前提** | `awkernel_lib::cpu::sanity_check()` が `num_cpu() >= 2` を assert。`kernel/src/lib.rs::main()` で CPU0 は `wake_task()` + sleep ループ専用、タスク実行は `1..num_cpu` のワーカのみ。`all_workers()` / `masked_workers()` は CPU0 を必ず除外。`scheduler.rs:552` 等で `1..num_cpu()` を走査。 | **最大の課題**。シングルコアでは何もスケジュールされない。 |
| B | **割り込み中のプリエンプション** | AArch64 では IRQ ハンドラ内（`handle_irqs(is_task)`）から `preemption()` → `context_switch` を関数呼び出しとして実行し、スタックを切り替える。 | Cortex-M では例外は Handler モード + MSP で動き、EXC_RETURN で戻る必要がある。Handler モードのまま別スレッドへ切り替えると、そのスレッドが Handler モードで走り続け、同優先度以下の割り込みが止まる。M-profile 固有の設計が必要。 |
| C | **プリエンプション通知 (IPI)** | プライマリ CPU が `send_ipi(PREEMPT_IRQ, cpu)` でワーカに通知。 | シングルコアでは「自分自身への IPI」になる。NVIC の `STIR` / `ISPR` で空き外部 IRQ をソフトウェアから pend できるので、`InterruptController::send_ipi` を NVIC で実装すれば抽象化を保てる見込み。 |
| D | **アンワインド** | `unwinding` クレートは x86_64/aarch64/riscv 等のみ対応で ARM EHABI 非対応。`catch_unwind` がタスク実行・プリエンプション・IRQ ハンドラで使われる。`-C panic=unwind` が Makefile で全体に付与。 | 初期は `panic=abort` + `catch_unwind` を「そのまま実行」する no-op 実装に切り替える cfg が必要。タスク単位の panic 隔離は失われる。 |
| E | **64bit アトミック** | `thumbv8m.main` は `target_has_atomic="64"` なし（riscv32imac と同じ）。`task.rs` の `PriorityInfo` は `target_pointer_width` で `AtomicU32` に切替済み。`dag.rs` に `AtomicU64` あり。 | M55（Armv8.1-M Mainline）には A-profile の LSE のような単一命令の CAS は無く、CAS は LDREX/STREX（acquire/release 版は LDAEX/STLEX）のリトライループで実現される。8/16/32bit は Rust の `compare_exchange` 等がそのまま使える。64bit の排他ロード/ストア（LDREXD/STREXD）は M-profile に無い。Armv8-M では例外の入口・出口でローカル排他モニタがクリアされるので、プリエンプションで LL/SC の途中に割り込まれても正しく再試行される（`context_switch` に `clrex` を入れておくのは安全側の対策）。`check_rv32` は通っているので同条件で通る見込み。**【確認済み】**`dag.rs` は 32bit では `Mutex<u64>` に切替済み（`dag.rs:270-273`）、`task.rs` の `AtomicU64` も `target_pointer_width` で cfg 済み（残りの `AtomicU64` は x86_64 専用コードのみ）。thumbv8m での実ビルド確認は Phase 0 で行う。必要なら `portable-atomic`（critical-section 実装はシングルコアなら PRIMASK で可）を検討。 |
| F | **MMU なし** | `Arch` トレイトは `paging::Mapper` を要求。DMA (`dma_map.rs`) 等は物理=仮想を前提にできる箇所もある。 | Mapper は恒等写像（`vm_to_phy` = 恒等、`map` は no-op または `Err`）で実装。MPU は後段。 |
| G | **awkernel_sync** | 外部リポジトリ。`x86`/`aarch64`/`rv32`/`rv64`/`std` の feature で arch 依存部（割り込み禁止・spin hint 等）を切替。 | `armv8m`（仮称）feature の追加が外部リポジトリに必要。 |
| H | **メモリ配置・サイズ** | `BACKUP_HEAP_SIZE = 64MiB`、rv32 の `HEAP_SIZE = 512MiB`。`NUM_MAX_CPU = 512` 固定長配列が約 40 箇所。 | AN547 の DDR（QEMU では 0x6000_0000 から最大 2GiB のはず → 要確認）を使えば QEMU 上は問題ない。実機を視野に入れるなら `NUM_MAX_CPU` とヒープサイズの arch 別設定化が必要。 |
| I | **ブート** | M-profile は VTOR（AN547 の初期値は 0x0 = ITCM のはず → 要確認）のベクタテーブルから初期 SP/PC を読む。 | ベクタテーブルを ITCM 0x0 に、本体（.text/.data/heap）を DDR に置くリンカスクリプトが必要。Secure 状態・SAU 無効なら MPC/PPC 未設定でも全領域にアクセス可能と確認済み（3.6）。 |
| J | **rv32 移植の完成度** | `context/rv32.rs` は `todo!()`、割り込みも TODO。32bit 版の参考実装としては不完全。 | 「32bit ポートの雛形」としてはビルド周りのみ流用可能。コンテキストスイッチ以降は AArch64 実装を参考にする。 |
| K | **形式検証モデル** | `specification/` の SPIN/TLA+ モデル（CPU sleep/wake, スケジューラ, コンテキストスイッチ）はマルチコア前提。 | シングルコアモード導入時にモデル更新 or 追加が必要（SPEC_TEST.md も）。 |

---

## 3. 主要な設計判断

### 3.1 シングルコア対応（論点 A, C）

**方針案 S1（推奨）: 「CPU0 がプライマリ兼ワーカ」モードを共通コードに導入する。**

- ワーカ集合の定義を一箇所に集約する。
  - `awkernel_lib::cpu` に `fn worker_cpus() -> CpuSet` / `fn is_worker(cpu_id) -> bool` / `fn first_worker() -> usize` を追加。
  - `num_cpu() == 1` のとき worker = `{0}`、それ以外は従来どおり `1..num_cpu`。
  - `all_workers()` / `masked_workers()` / `1..num_cpu()` ループ（`task.rs:305-314`, `task.rs:1657`, `scheduler.rs:552`, `clustered.rs:68` ほか）を置き換え。
- `sanity_check()` の `n >= 2` を `n >= 1` に緩和（シングルコア時は info ログで明示）。
- `kernel/src/lib.rs::main()` にシングルコア経路を追加:
  - CPU0 が初期化 → `task::spawn(main)` → `task::run()` に入る。
  - プライマリループの仕事（`wake_task()` による時限起床、`wake_workers()`）はタイマ割り込み・アイドル・キックに分散する（詳細は 3.1.1）。
  - `NUM_READY_WORKER` 待ちはスキップ。
  - CPU0 で `PREEMPT_IRQ` とタイマ IRQ を enable する（現状 `PREEMPT_IRQ` の enable はワーカ経路のみ: `kernel/src/lib.rs:153`）。`init_sleep()` → `task::run()`（`preempt::init()` を含む）の順序も CPU0 上で成立させる。
  - std: `SleepCpuStd::sleep` は `assert!(cpu_id > 0)` を持ち、`MUTEX_COND` は `[_; NUM_MAX_CPU - 1]`（`NUM_MAX_CPU=1` で長さ 0）なので、シングルコア時は CPU0 がこれを使わない経路にする（アイドルは `select::wait(dur)`。3.1.1 参照）。
- プリエンプション要求は「自分自身への `send_ipi(PREEMPT_IRQ, 0)`」として表現し、arch 側（NVIC の `STIR`）で実現 → スケジューラ側の変更を最小化。

**方針案 S2: マルチコア前提を保ったまま「疑似 CPU」を作る**（CPU0 のプライマリループを別スレッド＝別コンテキストとして時分割で動かす）。
- 共通コードの変更は少ないが、プライマリが常に CPU 時間を消費し、リアルタイム性の解析が複雑になる。不採用寄り。

**【決定】S1 を全アーキ共通で採用する。** x86_64 / AArch64 では `-smp 1` 起動時に CPU0 兼ワーカ経路に入る。x86 の LAPIC / AArch64 の GIC で自 CPU への IPI（self-IPI）が届くことを各アーキで確認する。

#### 3.1.1 プライマリ CPU の仕事の分散（決定）

**【決定】マルチコアは現状の挙動を維持し、シングルコア（`num_cpu() == 1`）のみ tickless ワンショットタイマで `timekeep()` をタイマ割り込み（T1）・アイドル（T2）・キック（T3）から回す。`timekeep()` は共通関数として切り出す。**

**現状のプライマリ（CPU0）ループの仕事**（`kernel/src/lib.rs::main`, `scheduler.rs::wake_task`）
1. `wake_task()`
   - (a) PrioritizedRR のタイムクォンタム判定: ワーカ CPU ごとに `invoke_preemption_tick()`。満了なら `get_next_task_if()` で次タスクを取り出し `push_preemption_pending` + IPI。
   - (b) `SLEEPING`（デルタリスト）の期限切れハンドラ実行 → タスクがキューに入り、必要なら各スケジューラの wake 経路がプリエンプション IPI を送る。
   - (c) 次に呼ぶべきまでの時間（スリープ先頭とクォンタムの小さい方）を返す。
2. `wake_workers()`: キューにタスクがあれば眠っているワーカを起こす。
3. 返り値の時間だけ `sleep_cpu(Some(dur))`（タイマで起床、1ms 未満なら 10µs のビジーウェイト）。
4. 他所からの「プライマリを起こす」要求 `wake_cpu(0)`: `sleep_task` / `sleep_until_task`（新しい期限の登録）、各スケジューラの enqueue 時（`prioritized_fifo.rs:71`, `prioritized_rr.rs:76`, `clustered.rs:86`, `panicked.rs:44`）。目的は「`wake_task()` を再評価させ、タイマ期限を引き直させる」こと。

**シングルコアで起きる問題**
- CPU0 は `run_main()` でタスクを実行し続けるので、上記 1〜3 を回す主体がいない。
- `wake_cpu(0)` は自 CPU 宛てなので no-op（`SleepCpuNoStd::wake_up` は自 CPU を無視）→ 期限の再評価要求が失われる。
- `sleep_cpu()` は復帰時にタイマを `disable()` する（`ResetTimer`）ので、タスク実行中はタイマが止まっている → スリープ期限・RR クォンタムがアイドルになるまで処理されない。

**提案: 「タイムキーパ」処理をワンショットタイマ駆動（tickless）で回す**

タイムキーパ処理 `timekeep()` := `wake_task()` を呼び、返り値 `dur` でワンショットタイマを再設定する（`None` ならタイマ停止）。これを次の 3 箇所（＋ディスパッチ点。「その他のシングルコア時の扱い」参照）から呼ぶ。

- **返り値が 0 / 極小値の場合**: `SleepingTasks::time_to_wait()` は期限が既に過ぎていると `Some(0)` を返す（`scheduler.rs:504`）。これをそのまま `timer::reset()` に渡すと x86 の LAPIC は停止し、次の期限を取りこぼす。`timekeep()` は「`dur` がタイマの最小分解能（アーキ別の定数）未満なら `wake_task()` をもう一度回す」ループにする。割り込み禁止時間を抑えるためループ回数に上限を設け、超えたら T1 を再 pend して戻る。タイマには 0 を渡さない。

| 契機 | 実行コンテキスト | 内容 |
|------|----------------|------|
| (T1) タイマ割り込み | 割り込みハンドラ | `timekeep()`。起床したタスクがより高優先度なら、既存の wake 経路が自 CPU に PREEMPT_IRQ を送る → 方式 A のトランポリンでプリエンプション |
| (T2) アイドル（`run_main` で実行可能タスクなし） | スレッド | 割り込み禁止 → `timekeep()` → キューが空なら「アトミックな待機」（確認と待機の間の取りこぼしを防ぐ）。ARM / RISC-V は割り込み禁止のまま WFI しても保留割り込みで起床する性質を使う。**x86 の `hlt` は IF=0 では起床しないので `sti; hlt`（割り込みシャドウ）を使う**。このため `Delay` にアーキ別のアトミック待機プリミティブ（仮称 `wait_interrupt_atomic()`）を追加する。既存の `SleepCpuNoStd::sleep` は「割り込み許可 → 状態確認 → 他 CPU からの `wake_up`」が前提で、自 CPU 宛て `wake_up` は即 return する（`sleep_cpu_no_std.rs:133`）ため、シングルコアではそのまま使わない |
| (T3) `wake_cpu(0)` の置き換え「キック」 | 呼び出し元 | 新 API `awkernel_async_lib::scheduler::kick_timekeeper()`。マルチコアでは従来どおり `wake_cpu(0)`、シングルコアでは T1 を **pend するだけ**（self-IPI、または Cortex-M なら `PENDSTSET`/NVIC の pend）。割り込み禁止中に呼ばれても、許可された時点で T1 が走る。**呼び出し元で `timekeep()` をインライン実行してはならない**（下記「キックの制約」） |

**キックの制約とコスト**
- `wake_cpu(0)` は `GLOBAL_WAKE_GET_MUTEX` を保持したまま呼ばれ（`prioritized_rr.rs:57-76` 等）、期限切れハンドラは `SLEEPING` ロック内で実行される（`scheduler.rs:486`）。`timekeep()` はこの両方のロックを取り得るので、キックをインライン実行するとデッドロックする。キックは必ず「割り込みの pend による遅延実行」とする。
- 「タイマを 0 で再設定して即時発火」は使わない。x86 の LAPIC は初期カウント 0 でタイマが停止するため、キックは self-IPI / pend で統一する。
- 各スケジューラは enqueue のたびに `wake_cpu(0)` を呼ぶので、素直に置き換えるとシングルコアでは wake 1 回につき T1 が 1 回入る。T1 の中で起こしたタスクの分も直後に空振りの T1 が走る。
- シングルコアで enqueue 時に本当に必要なのは RR クォンタムの再アームだけ（`scheduler.rs:579` の `NUM_TASK_IN_QUEUE == 0` なら `quantum_wait = None` とする最適化の裏返し）と、先頭より早いスリープ期限が登録されたときのタイマ再設定の 2 つ。「眠っているワーカを起こす」は不要。
- **enqueue 時のキックだけでは RR クォンタムのアームは足りない**（enqueue を伴わないディスパッチがある）。ディスパッチ点でのアームが別途必要（「その他のシングルコア時の扱い」参照）。
- **【決定】抑止策は段階的に入れる。** 空振りの T1 は性能を落とすだけで動作は壊さないので、まず単純な実装で正しさを確認し、計測してから最適化する。
  - 最初から入れる（抑止策 1）: `timekeep()` 実行中のキックは pend せず、フラグだけ立てて `timekeep()` の出口で再評価する。`timekeep()` 内に閉じた変更で、スケジューラ側に手が入らない。T1 直後の空振りがなくなる。
  - それ以外のキックは、初期実装では **`wake_cpu(0)` の呼び出し箇所をそのまま `kick_timekeeper()` に置き換え、毎回 pend する**。
  - Phase 1 でキック起因の T1 回数（うち空振りの割合）を計測し、問題になる場合に次を追加する:
    - 抑止策 2: enqueue 起因のキックは dirty フラグにし、T1 出口・ディスパッチ点・T2 で消化する（RR タスク実行中でクォンタム用タイマが未設定のときだけ即時 pend する）。
    - 抑止策 3: `sleep_task` / `sleep_until_task` 起因のキック（新しい期限の登録）は、先頭期限が早まった場合のみ pend する。
  - 抑止策 2・3 は各スケジューラの enqueue 経路と `sleep_task` に条件分岐が入り、「キックし忘れてタイマが設定されない」種類のバグの余地が増えるので、導入時は仕様モデルとテストを合わせて更新する。

**その他のシングルコア時の扱い**
- `wake_workers()` はシングルコアでは不要（唯一のワーカ＝自分は起きている）。
- `sleep_cpu()` の「復帰時にタイマ停止」はシングルコアでは行わない（タイマはタイムキーパが所有）。
- タイマ IRQ ハンドラの登録元を変える。現状は `sleep_cpu_no_std::init()` が `timer::reset(wakeup_interval())` を呼ぶハンドラを登録しており（`sleep_cpu_no_std.rs:226`）、これはタイムキーパの期限を上書きする。`awkernel_lib` から `awkernel_async_lib::scheduler::wake_task()` は呼べない（依存方向が逆）ので、シングルコア時は `init()` 側の登録を行わず、T1 ハンドラ（`timekeep()`）を kernel または `awkernel_async_lib` 側から登録する。
- `invoke_preemption_tick()` / `get_next_task_if()` の「プライマリ CPU でのみ呼ぶ」前提を、「タイムキーパ文脈で呼ぶ」に一般化する。シングルコアでは割り込み文脈で、実行中タスク（＝割り込まれたタスク）自身を対象に判定することになる。MCS ロックは割り込み禁止で保護されるので、`get_next_task()` の途中に割り込まれることはない（Cortex-M では例外入口で PRIMASK が立たないため、3.2 の「ハンドラ内は PRIMASK=1」が前提）。
- `period-index-propagation` の定期出力は T2（アイドル）へ移す。
- **【決定】RR クォンタムはディスパッチ点でアームする。** `run_main` が `get_next_task()` で PrioritizedRR タスクを取り出したら、シングルコアでは必ず `timekeep()` を呼ぶ（割り込み禁止のスレッド文脈でロックも保持していないので、インライン実行でよい）。
  - 理由: enqueue を伴わないディスパッチではキックが入らない。例: FIFO タスク C の実行中に RR タスク A, B が enqueue される（T1 は走るが実行中が RR でないので `quantum_wait = None`、スリープもなければタイマ停止）→ C がブロックし `run_main` が A を取り出す（enqueue なし）→ A が yield しない限りタイマが設定されず、B が永久に回らない。
  - マルチコアでは CPU0 ループの `dur.unwrap_or(1s)` が安全網になっており、同じシナリオでも最大 1 秒遅れで済んでいる（既存の潜在的な遅延。本計画のスコープ外だが、ワーカのディスパッチ時に `wake_cpu(0)` を入れれば解消できる）。シングルコアの tickless は `None` でタイマを止めるので、安全網がない。
  - `do_preemption` 経由で RR タスクへ切り替わる場合は、プリエンプトされた側の再 enqueue でキックが入るので追加の対応は不要。
- std ビルド（タイマ割り込みもプリエンプションもない）では、T2 に加え `run_main` のタスク切り替え時（ディスパッチ点）でも期限切れなら `timekeep()` を呼ぶ。no_std でも安全網として入れてよい（時刻比較 1 回のコスト）。
- std のプライマリループの `select::wait(dur)`（`kernel/src/lib.rs:119`）は fd イベントのポンプを兼ねている。シングルコア std の T2 は「`timekeep()` → `select::wait(dur)`」とする（`wake_cpu(0)` は std では `select::notify()` なので、キックはこれで起床できる）。タスクが走り続ける間は fd イベントが処理されない点は std シングルコアの制約として許容する。

**マルチコアでの挙動（変更なし）**
- 現状のマルチコアも、時刻管理は既に「CPU0 のワンショットタイマ（x86 は取りこぼし対策で周期モード）＋ `wake_cpu(0)` での再評価」という tickless 構造になっている。ワーカにティックはなく、IPI 駆動で動く。
- 提案はこの構造を変えず、`timekeep()` を共通関数として切り出すだけ。
  - マルチコア: CPU0 のループが `timekeep()` 相当（`wake_task()` → `wake_workers()` → `sleep_cpu(dur)`）を専用 CPU 上で繰り返す（＝ T2 を専用 CPU で回し続ける形）。タイマ割り込みは CPU0 を起こすだけ。`kick_timekeeper()` = `wake_cpu(0)`。
  - シングルコア: 同じ `timekeep()` をタイマ割り込み（T1）・アイドル（T2）・キック（T3）から呼ぶ。
- 実行時の分岐は `num_cpu() == 1` で行う（同じバイナリが `-smp 1` / `-smp N` の両方で動く）。
- マルチコアとシングルコアの性質の違い:
  - 時刻処理の干渉: マルチコアは専用 CPU で並行処理されるのでタスクに干渉しない。シングルコアでは割り込みとして実行中のタスクの時間を奪う。
  - 短い期限（1ms 未満）: マルチコアの CPU0 は 10µs 間隔のビジーポーリングで処理する。シングルコアではポーリングするとタスクが止まるので、常にタイマで処理する（タイマ分解能に依存）。
- タイマの共有: 各 CPU のタイマは「時刻管理の期限」と「IPI 取りこぼし対策の `reset_wakeup_timer()`（100µs, 仮想化 x86 は 1ms）」で共有されている。シングルコアでは他 CPU からの IPI がないので `reset_wakeup_timer()` は行わない（行うと期限が上書きされ、アイドル中も 100µs ごとに起きてしまう）。
- 将来の統一案（任意）: マルチコアの CPU0 も 1ms 未満の期限をタイマで待つようにすれば、ビジーポーリングをやめて省電力化できる。本計画のスコープ外。

**代替案と比較**
- 周期ティック（例: SysTick 1ms ごとに `wake_task()`）: 実装は最も単純だが、スリープ精度が 1ms 単位に落ちる（現状のマルチコアは 10µs 程度の分解能）。不要な割り込みも増える。→ 不採用寄り。ただし tickless 実装で問題が出た場合のフォールバック、およびデバッグ用オプションとして残す価値はある。
- タイムキーパを最高優先度のカーネルスレッドで回す（割り込みでは起こすだけ）: 割り込みハンドラ内の処理時間を短くできるが、プリエンプション 1 回分のコストが常に乗り、`no_preempt` 構成では動かない。→ 将来、割り込み応答時間が問題になったときの改善案。

**懸念・要確認**
- T1 で期限切れハンドラを割り込み文脈で実行するため、同時に期限切れになるタスク数に比例して割り込み禁止時間が伸びる（AArch64 などでも IRQ ハンドラからの wake は既にあるので、性質としては既存と同等）。
- シングルコアでは、他の割り込みの遅延の上限は T1 の `timekeep()` 実行時間で決まる（ハンドラ内は割り込み禁止のため。Cortex-M も 3.2 の決定により同じ）。T1 の最悪実行時間を計測し、問題になる場合は下記の「T1 の上限案」、または代替案の「タイムキーパを最高優先度のカーネルスレッドで回す」を検討する。**今は決めない**（当面の対象は QEMU でデバイス割り込みは UART 程度、ハンドラ 1 つあたりのコストも未計測、後から足しても他の設計に影響しないため）。
  - T1 の上限案: 1 回の T1 で処理する期限切れハンドラを K 個までとし、残っていればタイマは再設定せず T1 を再 pend して戻る。割り込み禁止時間の上限が「同時に期限切れになるタスク数 N に比例」から「K 個分で一定」になる。実装は `SleepingTasks::wake_task` のループにカウンタを足し「残りあり」を返す程度。
  - 前提（割り込み優先度）: 再 pend した T1 と待たされているデバイス割り込みのどちらが先に走るかは、割り込みコントローラの優先度で決まる（NVIC は同優先度なら例外番号の小さい方）。タイマが先に選ばれる設定では T1 が連続するだけで効果がないので、**タイマの優先度をデバイス割り込みより低くする**必要がある。x86 / AArch64 でも同様に確認する。
  - スケジューリング順序: 再 pend した T1 はハンドラ終了直後に走るので、最初の K 個だけ起きた状態でタスクが実行されることはない見込み（Cortex-M では PendSV が最低優先度のため）。他アーキで同じことが言えるかは要確認。
  - 合計の処理時間は減らない（割り込みの出入りの分だけわずかに増える）。得られるのは他の割り込みの応答性のみ。
  - 比較: 何もしない（変更なし、禁止時間は N に比例）／ 上限案（変更小、K 個分で一定、優先度設定が前提）／ カーネルスレッド化（変更大、禁止時間は最小、プリエンプション 1 回分のコストが常に乗り `no_preempt` 構成で動かない）。
- CPU sleep/wake の SPIN モデルはプライマリ/ワーカの分離前提 → シングルコア（自分で起床判定してから WFI）のモデルを追加する。
- キックは self-IPI / pend で統一する（x86 の LAPIC は初期カウント 0 でタイマが停止するため「0 で再設定」は不可）。x86 の LAPIC / AArch64 の GIC で、割り込みハンドラ内から送った self-IPI がハンドラ終了後に届くことを確認する。
- x86 のタイマは取りこぼし対策で周期モード。シングルコアの tickless では T1 のたびに再設定し、期限なし（`None`）のときは確実に停止させる。

**検証のしやすさ**: S1 は std ビルドで `num_cpu = 1` として起動できるようにすれば、ホスト上で単体テスト・結合テストできる（`make run-std` に CPU 数指定を追加）。M55 実装より先に S1 を std で完成させるのが安全。

### 3.2 コンテキストスイッチとプリエンプション（論点 B）

前提: スレッド（タスク）は **Thread モード + PSP**、例外ハンドラは **Handler モード + MSP**。

#### 問題の本質
- x86_64 / AArch64 では「割り込み処理中」は**スタック上のフレーム**としてのみ存在する。IRQ ハンドラ内で `context_switch` してスタックを替えても、CPU は単に別スレッドのコードを同じ特権レベルで実行するだけで、元スレッドに戻ったときに `iretq` / `eret` で割り込みから復帰する。
- Cortex-M では「Handler モードにいること」「どの例外が active か（IPSR, SCB の active ビット）」は**コアの状態**であり、スタックに紐付かない。Handler モードのまま Thread モードで止まっていたスレッドへ切り替えると、そのスレッドは Handler モード・MSP 前提外のまま走り続け、例外復帰（EXC_RETURN）が起きないので同優先度以下の割り込みが永遠にブロックされる。
- したがって「割り込みを契機にスレッドを切り替える」には、**一度例外から抜けてから切り替える**（方式 A）か、**切り替え自体を例外復帰で行う**（方式 B）のどちらかが必要。

#### M-profile 固有の前提: ハンドラ内は PRIMASK=1（決定）
- Cortex-M は例外に入っても PRIMASK が立たないので、ISR 内でも `are_enabled()` が true になる。
- `InterruptGuard` は drop 時に割り込み許可状態なら `voluntary_preemption()` を呼ぶ（`awkernel_lib/src/interrupt.rs:457-465`。awkernel_sync のガードも同様: `interrupt_guard.rs:85`）。
- そのままだと、T1 の `timekeep()` → wake 経路が `PREEMPTION_REQUEST` を立てた後のロック解放で、`preemption()` → `context_switch` が **Handler モードのまま**実行される（論点 B そのもの）。また優先度の異なる ISR 同士では「MCS ロックは割り込み禁止で保護される」が成り立たない。
- **【決定】例外入口スタブで `cpsid i`、例外復帰直前に `cpsie i` する。** 他アーキと同じ「ハンドラ内は割り込み禁止」に揃える（PRIMASK=1 でも STIR / PENDSVSET による pend は可能。PRIMASK は例外復帰で自動復元されないので、復帰前の `cpsie i` を忘れない）。
  - 例外: PendSV が偽フレームへ復帰する経路だけは、手順 2 のとおり PRIMASK=1 のまま復帰する。
  - 保険として `Interrupt::are_enabled()` を「PRIMASK=0 かつ IPSR=0」で実装することも検討する。
- 副作用と評価:
  - **フォールトのエスカレーション**: PRIMASK=1 の間は BusFault / UsageFault / MemManage（MSPLIM によるスタックオーバーフロー検出を含む）が個別に取れず、すべて HardFault になる。CFSR は残るので、HardFault ハンドラで `HFSR.FORCED` と CFSR を見て原因を分類・ダンプする。
  - **ハンドラ内で SVC は使えない**（HardFault になる）。PendSV 再利用案を採ったので影響なし。
  - **ハンドラ本体はネストしなくなる**: 高優先度割り込みもハンドラ実行中は待たされ、遅延の上限は「最長のハンドラ」で決まる。デバイス ISR は短いが、シングルコアの T1 は `timekeep()` を丸ごと実行するので、上限を決めるのは T1（3.1.1 の懸念を参照）。
  - **スタブの境界ではネストし得る**: 入口スタブの `cpsid i` を実行する前と、出口の `cpsie i` から `bx lr` までの間は、より高優先度の IRQ が割り込める。ハンドラ本体の外なので害はないが、スタブと per-CPU 状態（「ハンドラ内」フラグ等を持つ場合）はネストを前提に書く。MSP の消費もネスト段数分を見込む。全外部 IRQ を同一優先度にすればこの窓は消える（初期実装はこれを既定とする）。ただし 3.1.1 の「T1 の上限案」（タイマ優先度をデバイスより低くする）を採ると窓が復活する。
  - ただしネストを許しても得るものは少ない。awkernel は Thread モードでも MCS ロック保持中は割り込みを全禁止にするので、最悪遅延はもともと「最長のクリティカルセクション」で決まる。また、ネストした高優先度 ISR がカーネルのロックを取ると、割り込まれた側が同じロックを保持していた場合にデッドロックする。ネストを活かせるのはカーネル API を呼ばない ISR だけ。
  - 将来、低遅延の割り込みが必要になった場合は、割り込み禁止を BASEPRI で行い「カーネルが使う優先度以下」だけをマスクする。それより高い優先度は常に割り込み可能とし、そこに置く ISR はカーネル API を呼ばない規約にする（FreeRTOS の `configMAX_SYSCALL_INTERRUPT_PRIORITY` と同じ構成）。

#### 方式 A: Thread モードトランポリン（推奨）
既存の `preemption()` / `context_switch`（関数呼び出し型、callee-saved のみ保存）をそのまま使う。

1. 外部 IRQ（タイマ、自 CPU へ STIR で pend した PREEMPT_IRQ 等）→ `handle_irqs`。PREEMPT_IRQ を見つけたらその場では切り替えず、**タスク実行中（`get_current_task(cpu).is_some()`）の場合のみ** per-CPU の「プリエンプション要求」フラグと `SCB.ICSR.PENDSVSET` を立てて戻る。他アーキも同じ判定をしている（AArch64: `exception.rs:224` の `is_task`、x86: `interrupt_handler.rs:525`）。これがないと `run_main` のスケジューラループ中にもトランポリンへ入ってしまう。
2. PendSV（最低優先度なので、他の全ハンドラ終了後＝Thread モードへ戻る直前に tail-chain される）:
   - EXC_RETURN を見て、割り込まれたのが Thread モード + PSP であることを確認。
   - 元フレームが FP 拡張フレームで lazy stacking 中（FPCCR.LSPACT=1）なら、FP 命令を 1 つ実行して s0–s15/FPSCR（M55 では VPR も）を元フレームに確定させる（**これを忘れると後で未保存の領域から FP レジスタが復元される**）。
   - PSP 上の元フレームの下に偽の基本フレーム（PC = `preempt_trampoline`, xPSR = Thumb ビットのみ）を積む。元フレームの EXC_RETURN（FType ビット）もスタックに退避。偽フレームへ戻るための EXC_RETURN は、入口の値の **FType だけを 1（基本フレーム）に書き換えた値**を使う（他のビットはハードウェア値を再利用）。
   - アラインメント: 例外入口後の PSP は 8 バイト境界にある。EXC_RETURN を 1 ワードだけ退避すると境界が崩れるので、**退避は 2 ワード（EXC_RETURN + パディング）**とし、偽フレームの xPSR の bit 9（スタックパディング有無）は 0 にする。元フレームのパディングは元フレームの xPSR に記録済みなので触らない。
   - PRIMASK=1 にして例外復帰。
3. `preempt_trampoline`（Thread モード, PSP = 割り込まれたスレッドのスタック, 割り込み禁止）で `preemption()` を呼ぶ。中で `do_preemption` → `context_switch` により他スレッドへ切り替わる。これは Thread モード同士の普通の関数呼び出し型切り替え。
4. いずれこのスレッドに戻ってきたら `preemption()` から return。トランポリンは元の状態へ戻るために **例外復帰** を使う（Thread モードの命令列では xPSR の IT/ICI ビットや FP 拡張フレームを正確に復元できないため）:
   - `SVC` を使う案: ただし PRIMASK=1 のまま SVC を実行すると HardFault にエスカレートするので、`cpsie i` → `svc` の順にする。SVC ハンドラは自分のフレームを捨て、退避した EXC_RETURN で元フレームへ例外復帰。
   - PendSV を再利用する案: フラグを立てて PENDSVSET → `cpsie i` で即座に PendSV が入り、同様に元フレームへ例外復帰。
   - **【決定】PendSV 再利用案を採用**（SVC の PRIMASK エスカレーション問題を避け、SVC 番号を他用途に残すため）。また初期実装では FP lazy stacking を無効化（`FPCCR.LSPEN=0`）し、上記 2 の「lazy 状態の確定」処理を不要にする。
   - `cpsie` と例外発生の間に割り込みが入り得る。SVC 案なら再度のプリエンプション要求は 1 段ネストするだけだが、**PendSV 再利用案では pend ビットが 1 つしかないので、「復帰」と「新規プリエンプション要求」が 1 回の PendSV に潰れる**。次のように扱う:
     - per-CPU フラグを「復帰待ち」（トランポリンが立てる）と「プリエンプション要求」（手順 1 が立てる）の 2 つに分ける。
     - PendSV ハンドラは、まず「復帰待ち」なら自分のフレームを捨てて元フレームを復帰対象にし、その後「プリエンプション要求」が残っていれば元フレームの下に偽フレームを積み直す（または PENDSVSET を再度立てる）。要求を落とさないこと。
     - 2 回目の PendSV で捨てるフレームのサイズは、**その時点の EXC_RETURN の FType** で決める（トランポリン〜`preemption()` 内で FP を使うと拡張フレームになる）。
   - FP コンテキストの扱い: FType=1 で偽フレームへ復帰すると CONTROL.FPCA は 0 になる。元スレッドの s0–s15/FPSCR/VPR は元の拡張フレームに保存済み（LSPEN=0）なので問題ないが、`context_switch` の s16–s31 保存は **FPCA に依らず無条件**に行い、FPCA は `Context` に持たせない（元フレームへの例外復帰時に FType から復元される）。

- 利点:
  - `awkernel_lib::context::Context` トレイト、`task/preempt.rs` / `thread.rs`、スケジューラのコードが**他アーキと同一**のまま使える。
  - コンテキストスイッチの SPIN モデル（関数呼び出し型の切り替え）との対応が保たれる。
  - `preemption()` 内のスケジューラ処理（ヒープ確保・ログ等を含む）を Handler モードで長時間走らせずに済み、割り込み応答性への影響が小さい。
- 欠点:
  - プリエンプション 1 回あたり例外が 2 回（PendSV ×2）多く、偽フレーム構築も入るのでオーバーヘッドが増える。
  - **FP の即時保存コストは「FP 使用スレッドだけ」ではない**: `context_switch` が s16–s31 を無条件に保存・復元するので、`ASPEN=1` ではその時点で `FPCA=1` になる。初回のコンテキストスイッチ以降、FP を使わないスレッドも含めてほぼ全例外で拡張フレームが即時保存される（LSPEN=0）。FPCA が 0 に戻るのは基本フレームへ例外復帰したときだけ。無条件保存は正しさのために必要（偽フレームへの復帰で FPCA=0 になっても s16–s31 は生きている）なので設計は変えず、Phase 4 で割り込み 1 回あたりのコストとして計測する。
  - 偽フレーム、PendSV の 2 フラグ管理、FType/FPCA、EXC_RETURN の扱いなど M-profile 特有の落とし穴が多いアセンブリになる。初期実装では lazy stacking を無効化（FPCCR.LSPEN=0）して単純化する。
  - 割り込まれたスレッドのスタックに、元フレーム（基本 32B / FP+MVE 拡張で約 100B 強）＋退避した EXC_RETURN（2 ワード）＋トランポリンと `preemption()` 以下の呼び出しフレームが残ったまま休眠するので、スレッドあたりのスタック消費が増える（偽フレーム自体はトランポリンへの例外復帰で消費されるので残らない）。

#### 方式 B: FreeRTOS 型（PendSV 内でスタックを差し替える）
スレッドの切り替えを**常に PendSV の例外復帰で行う**。休眠中のスレッドのスタックには常にハードウェア例外フレーム + r4–r11（+ s16–s31）が積まれた形になる。

1. `context_switch(current, next)` を「切り替え要求（current/next を記録）+ PENDSVSET」として実装する。Thread モードから呼ばれた場合は即 PendSV が入り、Handler モード（IRQ 内）から呼ばれた場合は IRQ 終了後に PendSV が tail-chain される。
2. PendSV: r4–r11（FP 使用時は s16–s31）を現 PSP に push、PSP を `current` に保存、`next` の PSP をロードして pop、EXC_RETURN で復帰。

- 利点:
  - Cortex-M の定石であり、FreeRTOS / Zephyr / RTIC 等の実績ある手法。資料・デバッグ知見が多い。
  - 余分な例外は PendSV 1 回で済み、方式 A よりオーバーヘッドが小さい。FP lazy stacking とも素直に共存できる（EXC_RETURN の FType で s16–s31 保存要否を判定）。
- 欠点:
  - **`context_switch` が「呼ぶとすぐ切り替わる関数」ではなくなる**。Handler モードから呼ぶと、切り替えは IRQ を抜けた後に遅延して起きる。awkernel の `do_preemption` / `yield_preempted_and_wake_task` / `re_schedule` は「`context_switch` から戻ってきたら自分が再開された」ことを前提に後処理（`re_schedule()`、スレッドプールへの返却、`set_current_context` 等）を書いているため、この前提が崩れる。
    - 結局、`preemption()` を Handler モードで実行し切り替えだけ PendSV に遅延させる形になり、`take_current_context` / `set_current_context` / スレッドプール操作のタイミングを M-profile 専用に作り直す必要がある。
  - `task/preempt.rs` に Cortex-M 専用の分岐が入り、コンテキストスイッチ / スケジューラの仕様モデルとの対応を再検討する必要がある。
  - スケジューラ処理（`do_preemption` 内のヒープ確保・ロック・ログ）が Handler モードで走るため、その間は同優先度以下の割り込みが止まる（AArch64 の現状と同等ではある）。

#### 比較まとめ

| 観点 | A: トランポリン | B: FreeRTOS 型 |
|------|----------------|----------------|
| 共通コード（preempt.rs, thread.rs, scheduler）の変更 | なし | あり（M 専用分岐） |
| `Context` トレイト・`context_switch` の意味 | 他アーキと同一 | 遅延切り替えに変わる |
| 仕様モデルとの対応 | 維持 | 再検討が必要 |
| プリエンプションのオーバーヘッド | 大きめ（例外 +2 回） | 小さい（PendSV 1 回） |
| アセンブリの難所 | 偽フレーム、PendSV の 2 フラグ管理、FType/FPCA | 比較的定石 |
| スレッドあたりスタック消費 | 多め | 標準的 |
| 実績 | 少ない（独自） | 多い |

**【決定】方式 A（Thread モードトランポリン）で進める。**awkernel の「プリエンプションはスレッドの関数呼び出し型切り替え」というアーキ非依存の設計と検証資産を守れるため。オーバーヘッドは Phase 4 で計測し、問題なら B（または「同一スレッド内で完結する場合は B 的な短絡経路」）を再検討する。

- 割り込み禁止は PRIMASK（全禁止）を基本とし、将来 BASEPRI による優先度付き禁止を検討。`Interrupt::get_flag/set_flag` は PRIMASK 値で実装。
- `context_switch` の保存対象: r4–r11, sp(PSP), lr、s16–s31（FPCA に依らず無条件）。**【決定】FPSCR は `context_switch` で保存しない**（下記）。MVE の `VPR` が callee-saved かは AAPCS を要確認。PSPLIM も保存対象（下記）。
- **【決定】スタックリミット（MSPLIM / PSPLIM）でスタックオーバーフローを検出する。** MMU / MPU がない M55 では、何もしなければスタックあふれは隣接メモリを黙って壊す。方式 A は割り込まれたスレッドのスタックに元フレーム＋偽フレームを積むので、検出手段の価値が高い。比較はハードウェアが行うので実行時コストはほぼゼロ。
  - 仕組み: SP を更新する命令や例外入口のフレーム積みで SP が下限を下回ると、書き込みは行われず UsageFault（`UFSR.STKOF`）になる。
  - **MSPLIM（Phase 2）**: リセットハンドラで設定する（1 命令）。ブートスタック兼ハンドラスタックのあふれを検出。共通コードの変更なし。
  - **PSPLIM（Phase 4）**: `context_switch` で PSP と一緒に切り替える。
    - `Context` トレイトにはスタック下限を渡す口がない（`set_stack_pointer` / `set_entry_point` / `set_argument` のみ）。デフォルト実装が no-op の `set_stack_limit(&mut self, limit: usize)` を追加し、`task/preempt/thread.rs` の `with_stack_and_entry`（`stack_mem` が下限）から呼ぶ。他アーキは no-op のまま。
    - 最初のワーカスレッド（`run_main` に入る元のスレッド。`stack_size: 0` で表現）の下限はリンカスクリプトのシンボルから設定する。
    - 切り替え順序: 方式 A の `context_switch` は Thread モードで PSP 自身を使いながら切り替えるので、新しい SP が古い下限より低いとその場でフォールトする。**「PSPLIM を 0 にする → SP を切り替える → 新しい PSPLIM を設定する」**の順にする。
    - `Context` トレイトの変更が想定より大きくなる場合は PSPLIM を「将来」に回す（MSPLIM は入れる）。
  - フォールト時は回復しない: あふれたスレッドには例外フレームも積めないので、そのスレッドへは戻れない。どのタスクがあふれたかをログに出して停止する。`context_switch` 中やハンドラ内（PRIMASK=1）で起きた場合は HardFault にエスカレートするので、CFSR 分類で `STKOF` を拾う。
  - 要確認: QEMU `mps3-an547` でスタックリミットが機能するか（Phase 0 で、わざとあふれさせて確認）。`msr psp` による SP レジスタへの直接書き込みがリミット検査の対象になるか（PendSV で偽フレームを積む処理に関係。Armv8-M ARM で確認し、対象外なら PendSV 内で明示的に下限と比較する）。
- FPSCR を保存しない理由と制約:
  - `context_switch` は関数呼び出しとして実行される。呼び出し境界では条件フラグ（NZCV）は保持不要で、LTPSIZE（M55 の低オーバーヘッドループ / テール予測用）はループ外なので既定値。意味を持つのはモードビット（丸めモード, FZ, DN）と累積例外フラグだけ。
  - ループ途中など FPSCR が生きている状態での切り替えは割り込み起因のプリエンプションだけで、この場合はハードウェアが拡張フレームに FPSCR を保存し、元フレームへの例外復帰で復元する（LSPEN=0 なので即時保存）。トランポリン側は FPCA=0 で始まり、最初の FP 使用時に FPSCR が FPDSCR から初期化される。
  - 制約: **FPSCR のモードビットと累積例外フラグは全スレッド共有で、かつ任意の時点で既定値に戻り得る**（AArch64 実装が FPCR を保存していないのと同じ扱い。加えて M-profile では、基本フレームへ例外復帰して FPCA=0 になった後の最初の FP 使用で FPDSCR から再初期化される）。既定の丸めモードだけを使うコードなら影響しない。FFI 経由の C コードが `fesetround()` 等で丸めモードを変えると他スレッドに漏れる。問題になったら `vmrs` / `vmsr` での保存（2 命令 + 1 ワード）を後から追加する。
  - 要確認（実装時に Armv8-M ARM で確認）: FPCA=0 からの FP 使用で FPSCR が FPDSCR から初期化されること、FPDSCR の LTPSIZE 既定値。

### 3.3 パニック処理（論点 D）

- Phase 2〜4: `panic = "abort"` 相当。`awkernel_lib::unwind::catch_unwind` に `armv8m` 用の「f() をそのまま呼んで Ok を返す」実装を追加。panic ハンドラはログ出力後に停止（あるいはシステムリセット）。Makefile の `-C panic=unwind` を M55 では外す。
- Phase 6: ARM EHABI 対応 unwinder（`unwinding` クレートへの純 Rust 実装の追加）で unwind 化する。

#### 調査結果（2026-11-30, nightly-2026-11-09 で検証）
- `thumbv8m.main-none-eabihf` でも `-C panic=unwind` + `-Zbuild-std=core` でビルド可能（`#[lang = "eh_personality"]` の提供が必要。現状は `unwinding` クレートの `personality` feature が提供）。Drop を持つ関数にランディングパッドと `_Unwind_Resume` 呼び出しが生成されることを確認。
- 生成される巻き戻し表は **ARM EHABI 形式（`.ARM.exidx` / `.ARM.extab`）のみ**で、`.eh_frame` は出ない。参照シンボルは `__aeabi_unwind_cpp_pr0/pr1`, `rust_eh_personality`, `_Unwind_Resume`。
- Rust 標準ライブラリの `unwind` クレートは `target_os = "none"` 向けにアンワインダを提供しない。EHABI 版 `rust_eh_personality` は `std`（`std/src/sys/personality/gcc.rs`）にしかない。
- 現行の `unwinding` クレート（0.2.11）は DWARF `.eh_frame` 専用で、arch も x86/x86_64/aarch64/riscv/loongarch のみ → **そのままでは M55 で使えない**。

#### unwind 対応に必要なもの
1. EHABI アンワインダ本体: `_Unwind_RaiseException`, `_Unwind_Resume`, `_Unwind_VRS_Get/Set`, `__aeabi_unwind_cpp_pr0/1/2`（コンパクト形式の命令列インタプリタ）, `_Unwind_Backtrace`, `.ARM.exidx` の二分探索（リンカスクリプトで `__exidx_start/__exidx_end` を定義）。
2. EHABI 版 `rust_eh_personality`（std の gcc.rs を移植。LSDA 解析は DWARF 版と共通）。
3. `begin_panic` / `catch_unwind`: 例外オブジェクトが Itanium の `_Unwind_Exception` ではなく EHABI の `_Unwind_Control_Block` になる。
4. アセンブリ関数（`context_switch`, PendSV, トランポリン, リセットハンドラ）に `.fnstart` / `.cantunwind` / `.fnend` を付け、例外境界を越えて巻き戻さないようにする。
5. `kernel/src/nostd.rs` のバックトレース（`_Unwind_Backtrace`）も EHABI 版に。

#### 実現方法の選択肢
- (a) **`unwinding` クレートに ARM EHABI 対応を追加（純 Rust）**: awkernel の `awkernel_lib::unwind` / `nostd.rs` の API を変えずに済み、C ツールチェーン不要。upstream 貢献にもなる。作業量は中〜大。
- (b) LLVM libunwind（EHABI・bare-metal 対応済み）を `cc` でビルドしてリンク: 実績は最大だが、ビルドに clang 等の C/C++ クロスツールチェーンが必要になる。personality と catch_unwind は Rust 側で別途必要。
- (c) arm-none-eabi-gcc の libgcc のアンワインダをリンク: ツールチェーン依存が増え、GCC ランタイム例外付き GPL のライセンス確認も必要。不採用寄り。

#### メモリへの影響
- `.ARM.exidx`（1 関数 8 バイト）+ `.ARM.extab` + ランディングパッドの分だけ、コードと ROM/RAM 使用量が増える。小容量 SRAM の実機では無視できない可能性があるので、Phase 2 で abort 版と unwind 版のサイズを比較する。
- panic=abort をビルド時に選べる構成（feature）は、unwind 対応後も残す。

### 3.4 新 feature / ターゲット命名

- Rust ターゲット: `thumbv8m.main-none-eabihf`（組み込み。カスタム JSON は Helium を有効化したくなったら検討: `-C target-cpu=cortex-m55` で `mve.fp` が有効になるかを確認）。
- **【決定】feature 名: アーキ `armv8m`、ボード `mps3_an547`**（AArch64 の `aarch64` + `aarch64_virt` と同じ 2 段構成。`mps3_an547` は `armv8m` を含意する）。
- ディレクトリ:
  - `awkernel_lib/src/arch/armv8m{.rs,/}`、`awkernel_lib/src/context/armv8m.rs`
  - `kernel/src/arch/armv8m{.rs,/}`（`kernel_main.rs`, `exception.rs`, `config.rs`, `console.rs`, `vector.S` 等）
  - `kernel/ld/armv8m-mps3-an547.lds`、`kernel/build.rs` に分岐追加
  - `awkernel_drivers`: CMSDK APB UART、NVIC（`InterruptController`）、タイマ（`timer::Timer`）
- 時刻源とワンショットタイマの割り当て（Phase 0 で確定）:
  - SysTick は 24bit のダウンカウンタで、ワンショットに使うと単調時計（`uptime`）を兼ねられない。両方を SysTick 1 本で賄わない。
  - 第一候補: SSE-300 のシステムカウンタ（64bit）を `uptime` に、コンペア式のシステムタイマをワンショットに使う（tickless 向き）。**QEMU の `mps3-an547` が実装しているかは未検証 → Phase 0 で確認**。
  - 代替: フリーランの CMSDK タイマ（32bit, ロールオーバーを 64bit に拡張）を `uptime` に、SysTick または別の CMSDK タイマをワンショットに使う。
  - DWT CYCCNT は QEMU で実装されていない可能性が高い（未検証）。`Delay` と Phase 4 の計測は上記カウンタに寄せる。

### 3.5 `NUM_MAX_CPU` のコンパイル時設定（決定事項）

- **【決定】環境変数 `AWKERNEL_NUM_MAX_CPU` で設定する。** `option_env!` で読み、`const fn` でパースする（未指定時は従来どおり 512）。不正値（数値でない、0、上限超過など）は const 評価時に panic させてコンパイルエラーにする。
  - `option_env!` は rustc の dep-info に記録されるので、値を変えれば cargo が再ビルドする。
  - Makefile で M55 向けは `AWKERNEL_NUM_MAX_CPU=1` を渡す（他アーキはデフォルト）。
  - 渡し忘れ対策: Makefile を通さず cargo エイリアス（`check_armv8m` 等）を直接叩くと黙って 512 でビルドされる。`armv8m` feature では `const _: () = assert!(NUM_MAX_CPU <= 上限);` のガードを入れ、コンパイルエラーにする。
  - 代替案の cargo feature（`max_cpu_1`, `max_cpu_8`, …）は排他 feature になり cargo の加算的 feature の原則に反するので不採用寄り。
- `CPU_SET_WORDS` は `NUM_MAX_CPU.div_ceil(64)` にする（1 CPU で 0 にならないように）。`affinity_btree_queue::CpuMask<1>` で問題ないか確認。`NUM_MAX_CPU` が 64 の倍数でない場合、`CpuSet::all()` に範囲外のビットが立つので、`masked_below(num_cpu)` を経由しない使用箇所がないか確認する。
- `NUM_MAX_CPU - 1` 長の配列（`sleep_cpu_std.rs` の `MUTEX_COND`）が `NUM_MAX_CPU=1` で長さ 0 になる点に対応する。
- `cpu.rs` の単体テストは複数ワード前提のものがある。`make test` を既定値と `AWKERNEL_NUM_MAX_CPU=1` の両方で通す。
- これとは別に、S1 で意味が変わるテストがある: `cpu.rs:157` の `assert!(all_workers(1).is_empty())` は S1 では `{0}` になる。`all_workers` / `masked_workers` のテストと doc コメント（`cpu.rs:80` 付近の「2 CPU 以上が必要」）を S1 の定義に合わせて書き換える。
- 起動時に `num_cpu() <= NUM_MAX_CPU` を assert（x86 の APIC ID → CPU ID 割り当て等で超過しないか確認）。
- 影響範囲: `[_; NUM_MAX_CPU]` の per-CPU 配列約 40 箇所（`awkernel_lib`, `awkernel_async_lib`）。テストで `NUM_MAX_CPU` を直接使っている箇所も確認。
- 他の大きな静的領域（`BACKUP_HEAP_SIZE = 64MiB`、スタックサイズ、ヒープサイズ）も arch / ボード別設定に寄せる。

### 3.6 セキュリティ状態と QEMU AN547 のメモリマップ

#### 確認済みの事実（QEMU 8.2.2 の `info mtree -f` と v8.2.0 ソース）
| 領域 | NS エイリアス（IDAU bit28=0） | S エイリアス（bit28=1） | サイズ | MPC |
|------|------------------------------|------------------------|--------|-----|
| ITCM | 0x0000_0000 | 0x1000_0000 | 512KiB | なし |
| SRAM | 0x0100_0000 | 0x1100_0000 | 2MiB | MPC0 |
| DTCM | 0x2000_0000 | 0x3000_0000 | 512KiB | なし |
| SRAM 2 | 0x2100_0000 | 0x3100_0000 | 4MiB | なし |
| QSPI (ROM) | 0x2800_0000 | 0x3800_0000 | 8MiB | MPC1 |
| DDR（`-m` の RAM） | 0x6000_0000–0xDFFF_FFFF の 1 領域（エイリアスなし。256MiB ごとに IDAU の S/NS が交互） | ← | 2GiB | MPC2 |
| UART0〜 | 0x4930_3000〜（PPC 経由） | 0x5930_3000〜（推定） | 4KiB 各 | PPC |
| SysTick | 0xE000_E010（Secure 用）/ 0xE002_E010（NS 用） | | | |

- `-m` は既定値（64bit ホストで 2GiB）と完全一致しないと QEMU が終了する → `-m` は指定しない。
- MPC のリセット時 LUT は全 0 = 「Secure トランザクションのみ通す」。PPC も同様に Secure のみ許可（要実機確認）。
- SAU はリセット時に無効かつ `ALLNS=0` → 全アドレスが Secure 扱い（IDAU と SAU の「より Secure な方」が採用されるため）。
- したがって **Secure 状態のままなら SAU / MPC / PPC を一切設定せずに全メモリ・全周辺機器にアクセスできる**。

#### 方針（決定）
- 初期は Secure のまま動かす（設定不要で最短）。
- ただし将来の Non-secure 移行（TF-M 等と組み合わせる実機想定）を容易にするため:
  - カーネル本体は DDR の **IDAU で NS になる範囲（0x6000_0000〜0x6FFF_FFFF 等）** に配置、周辺機器は **NS エイリアス（0x4xxx_xxxx）** を使う。Secure 実行中は SAU 無効なのでどちらも Secure 扱いになり問題なく動き、NS 移行時にアドレスを変えずに済む。
  - アドレス定数はボード設定（`mps3_an547`）に集約し、ハードコードしない。
  - PendSV / トランポリンでは EXC_RETURN を固定値で書かず、ハードウェアが渡した値を保存・再利用する（Secure では ES=1 となり NS と値が異なるため）。偽の基本フレームへ戻るときだけ FType ビットを 1 に書き換える（3.2）。
- NS 移行時に必要になるもの（将来フェーズ）: Secure 側ブートスタブ（SAU 領域設定、MPC LUT・PPC の NS 許可、`NVIC_ITNS` で割り込みを NS へ、`VTOR_NS`/`MSP_NS` 設定、`BLXNS` で NS リセットハンドラへ）。awkernel 本体は NS 側で動き、Secure 専用レジスタ（例: `AIRCR` の一部）に触れないようにする。

---

## 4. フェーズ計画

### Phase 0: 下調べ・環境（〜数日）
- [x] AN547 のメモリマップ（ITCM/SRAM/DTCM/DDR）、MPC/IDAU の初期状態を確認（3.6）。
- [x] UART/タイマの IRQ 番号、初期 VTOR_S（0x0 か 0x1000_0000 か。ITCM はエイリアスなのでどちらでも同じ実体）、PPC の初期状態を、最小ブートイメージで実際に確認。→ ベクタテーブルを 0x0 に置いて起動できた。PPC/MPC 未設定で UART・タイマにアクセスできた。システムタイマ 0 の IRQ は 3。UART はポーリングで使用（IRQ 未使用）。NVIC は 128 IRQ。
- [x] `rustup target add thumbv8m.main-none-eabihf --toolchain nightly-2026-11-09`（もしくは build-std）。→ `-Zbuild-std` を使うのでターゲットの追加は不要。
- [x] `awkernel_sync` に `armv8m` feature を追加（ローカル `feature/armv8m` ブランチ）。
- [x] awkernel から当該ブランチを参照する方法（`[patch]` / path 依存）を決め、上流へ PR。→ tier4/awkernel_sync#3 でマージ済み。Cargo.lock の参照（26a56a8）に含まれるので追加の設定は不要。
- [x] `dag.rs` 等の `AtomicU64` が 32bit で cfg 済みであることをソースで確認（論点 E）。
- [x] `awkernel_lib` / `awkernel_async_lib` と外部依存が thumbv8m で `cargo check` を通るか確認。
- [x] QEMU `mps3-an547` で MSPLIM / PSPLIM によるスタックオーバーフロー検出（`UFSR.STKOF`）が機能するか、最小ブートイメージで確認（3.2）。→ PSPLIM で STKOF を確認（タスクの深い再帰で UsageFault、CFSR = 0x0010_0000）。`msr psp` と PendSV のメモリ書き込みは検査対象外なので、PendSV で明示的に下限と比較する。
- [x] 時刻源とワンショットタイマの確定（3.4）: QEMU `mps3-an547` の SSE-300 システムカウンタ / システムタイマ、CMSDK タイマ、DWT CYCCNT の実装状況を最小ブートイメージで確認。→ **決定: SSE-300 システムカウンタ（32 MHz、制御フレーム 0x5810_0000 で有効化）をシステムタイマ 0（0x4800_0000, IRQ 3）の CNTPCT で読み `uptime` に、同じフレームの CNTP_CVAL をワンショットに使う。** ゲストの uptime とホストの実時間が一致することを確認。DWT CYCCNT は未確認（不要になった）。

### Phase 1: シングルコア対応（共通コード, std で検証）
- [x] `worker_cpus()` 等の導入と `1..num_cpu` / `without(0)` 箇所の置換。
- [x] `sanity_check` 緩和、`kernel::main()` のシングルコア経路。
- [x] `timekeep()` の切り出し、`kick_timekeeper()` の導入（`wake_cpu(0)` 呼び出し箇所の置き換え）、シングルコア時の T1/T2/T3 実装、自 CPU へのプリエンプション要求（3.1.1）。
- [x] キックは self-IPI / pend のみとし、インライン実行しない。初期実装は毎回 pend し、抑止策 1（`timekeep()` 実行中は pend せず出口で再評価）だけ入れる（3.1.1「キックの制約とコスト」）。
- [x] キック起因の T1 回数と空振りの割合を計測し（チャネル / pubsub を多用するテストアプリで）、抑止策 2・3（enqueue 起因の dirty フラグ化、期限が早まった場合のみ pend）の要否を判断。→ チャネルの往復でキックの 99.97% が空振りで、実行時間の約 25%（RR では約 60%）を占めたので、抑止策 2・3 を実装した（§7.1）。実装は dirty フラグではなく「タイマの発火時刻を記録し、タイマが間に合わないときだけキックする」形にした（`timekeeper.rs` のモジュールドキュメント、mdbook の Single CPU 章）。ディスパッチ点アームも同じ条件で省略する。
- [x] `Delay` にアトミック待機プリミティブを追加（x86 は `sti; hlt`、ARM / RISC-V は割り込み禁止のまま WFI）し、T2 で使う。
- [x] シングルコア時は `sleep_cpu_no_std::init()` のタイマハンドラ登録を行わず、T1 ハンドラを kernel / `awkernel_async_lib` 側から登録する。
- [x] CPU0 で `PREEMPT_IRQ` / タイマ IRQ を enable する。
- [x] std のシングルコア経路: `SleepCpuStd` の `cpu_id > 0` 前提と `MUTEX_COND` の長さ、T2 を「`timekeep()` → `select::wait(dur)`」にする。
- [x] シングルコア時は `sleep_cpu()` 復帰時のタイマ停止と `reset_wakeup_timer()` を行わない。
- [x] `timekeep()` は返り値が 0 / タイマ最小分解能未満なら `wake_task()` を再実行し（回数上限つき、超えたら T1 を再 pend）、タイマに 0 を渡さない（3.1.1）。
- [x] `run_main` のディスパッチ点で、PrioritizedRR タスクを取り出したら必ず `timekeep()` を呼ぶ（クォンタムのアーム。3.1.1）。（実装済み。下記の専用シナリオのテストは未作成。`test_prioritized_rr` の 1 CPU での均等なローテーションは確認済み）テスト: FIFO タスク実行中に RR タスクを 2 つ enqueue → FIFO タスクがブロック → RR タスクが yield しなくても 2 つが交互に回ること。→ `test_rr_dispatch_quantum` を追加（M55、aarch64_virt と x86_64 の `-smp 1`/`-smp 4` で合格。アームを外すと M55 で失敗することも確認）。スモークテストに含む。
- [x] `run_main` のディスパッチ点での期限チェック（std のシングルコア動作用、no_std でも安全網）。
- [x] std ビルドで `num_cpu = 1` 起動オプションを追加し、既存のテストアプリ（`test_pubsub`, スケジューラ系テスト等）が通ることを確認。→ `AWKERNEL_NUM_CPU=1`。ビジーウェイトするテスト（`test_prioritized_rr`, `test_async_mutex`）は std にプリエンプションがないため 1 CPU では他タスクが止まる（仕様どおり）。
- [x] x86_64 / AArch64（aarch64_virt）を QEMU `-smp 1` で起動し、self-IPI によるプリエンプションを含めて動作確認。→ x86 は 1 CPU で TSC 同期が CPU0 を永久に待たせていたので修正。
  - 事前確認（別件）: x86 の `preemption` ハンドラ（`kernel/src/arch/x86_64/interrupt_handler.rs:519-525`）は、非 perf ビルドで実行中タスクがないと `eoi()` の前に `return` している（ベクタ 255）。意図どおりか確認する。シングルコアの self-IPI では「届いた時点でタスクなし」が起きやすい。→ **バグだったので修正**（EOI を先に送る。別コミット）。
- [x] `NUM_MAX_CPU` のコンパイル時設定化（3.5）。`AWKERNEL_NUM_MAX_CPU=1` で std / x86_64 がビルド・動作することを確認。`make test` を既定値と 1 の両方で通す。
- [x] 仕様モデル（CPU sleep/wake, スケジューラ）への影響を評価し、必要なら SPIN/TLA+ モデルを追加。→ 既存の wake_workers モデルはマルチコア（変更なし）。シングルコアの時刻管理（T1/T2/T3、キック抑止、ディスパッチ点アーム、アトミック待機）の SPIN モデルを `specification/awkernel_async_lib/src/scheduler/timekeeper_single_cpu` に追加し、SPEC_TEST.md を更新。性質は「ブロック中の sleep の期限を取りこぼさない」「キューにタスクがあるとき RR タスクがクォンタムを超過しない」。バグを注入したモデルで違反が検出されることも確認。
- ※ このフェーズ単体で PR にできる（M55 と独立）。レビューと `git bisect` のため、次の 3 PR に分ける:
  1. `NUM_MAX_CPU` の環境変数化（3.5）
  2. `worker_cpus()` 等への置換（挙動は変えない。`num_cpu() >= 2` の assert は維持）
  3. シングルコア経路と `timekeep()`（`sanity_check` 緩和を含む）

### Phase 2: ビルド骨格と起動（"Hello from Cortex-M55"）
- [x] feature / cargo alias（`armv8m`, `check_armv8m`, `clippy_armv8m`）/ Makefile ターゲット（`armv8m`, `check_armv8m`, `qemu-mps3-an547`）。
- [x] リンカスクリプト（ベクタテーブル @ITCM、本体 @DDR）、`build.rs` 分岐。
- [x] リセットハンドラ: .bss クリア、.data コピー（必要なら）、FPU 有効化（CPACR）、VTOR 設定、MSP/PSP 設定、MSPLIM 設定（3.2）→ `kernel_main`。
- [x] CMSDK UART による早期コンソール、ヒープ初期化（TLSF）、logger。
- [x] `awkernel_lib` arch 実装: `CPU`（常に 0）、`Interrupt`（PRIMASK）、`Barrier`（dmb/dsb/isb）、`Delay`（Phase 0 で確定した時刻源を使う。3.4）、`Mapper`（恒等）、`Dvfs`/`Power` スタブ。
- [x] panic=abort 対応（3.3）。
- [x] 参考計測: 同じ構成を panic=unwind（ダミー personality）でもビルドし、abort 版とのサイズ差（`.text`, `.ARM.exidx`, `.ARM.extab`）を記録。→ §7.4。
- 完了条件: QEMU で起動ログと `userland::main` の起動まで（プリエンプションなし）。

### Phase 3: 割り込み・タイマ・協調スケジューリング
- [x] NVIC ドライバ（`InterruptController`: enable/disable/pending/`send_ipi` を STIR で実装）。
- [x] 例外ハンドラ（HardFault/MemManage/BusFault/UsageFault のダンプ、外部 IRQ → `handle_irqs`）。HardFault ハンドラは `HFSR.FORCED` と CFSR を見て、エスカレートしたフォールトの原因を分類する（ハンドラ内は PRIMASK=1 のため。3.2）。
- [x] 例外入口スタブで `cpsid i`、復帰直前に `cpsie i`（ハンドラ内は PRIMASK=1。3.2）。ハンドラ内のロック解放で `voluntary_preemption()` が走らないことを確認。全外部 IRQ は同一優先度に設定し、スタブはネストを前提に書く（3.2）。
- [x] `awkernel_lib::interrupt` に armv8m 用の IRQ ディスパッチを追加する。（x86 の `handle_irq(irq)` を armv8m でも使う。PREEMPT_IRQ は kernel のスタブで振り分け）既存の `handle_irqs` は `cfg(feature = "aarch64")` で、PREEMPT_IRQ を見つけると `preemption()` を直接呼ぶ（`interrupt.rs:364`）。armv8m 版は呼ばずに「プリエンプション要求」フラグ + PENDSVSET とする（Phase 3 ではフラグを立てるだけ、PendSV 側は Phase 4）。
- [x] `run_main` の poll 前後の `interrupt::enable()` / `disable()`（`task.rs:1322-1345`）の cfg に `target_arch = "arm"` を追加する。現状は aarch64 / x86_64 限定で、足さないとタスク実行中ずっと PRIMASK=1 のままになり、T1 もプリエンプションも入らない（`no_preempt` の sleep は T2 で動いて見えるので気づきにくい）。確認: ビジーループするタスクの実行中に T1 が入ること。
- [x] タイマドライバ（`timer::Timer`、Phase 0 で確定した時刻源）とアトミック待機（WFI）。
- [x] `no_preempt` 構成で async タスク・sleep・チャネル・pubsub が動くことを確認。→ no_std のビルドを修正（`task::run()` の `preempt::init()` を cfg、`no_preempt` 時は `task::preemption`/`voluntary_preemption` を no-op で提供、kernel・userland に `no_preempt` feature を追加）。M55 で起動・シェル・`test_dag`（pubsub・DAG）・`test_prioritized_fifo` を確認し、`test_dag` をスモークテストに追加。CI で x86 / aarch64_virt / armv8m の `no_preempt` を clippy。（プリエンプションありの構成では sleep・チャネル・DAG・シェルの動作を確認済み。`test_pubsub` は panic テストを含むため panic=abort では停止する）。なお `no_preempt` は no_std のカーネルではどのアーキでもビルドできない（`kernel` が `task::preemption` を無条件に登録し、`task::run()` も `preempt::init()` を無条件に呼ぶ。main でも同じ）。M55 固有の問題ではないので別件とする。
- [x] T1（`timekeep()`）の最悪実行時間を計測する（多数のタスクが同時に期限切れになるケースを含む）。割り込み遅延の上限として記録し、対策の要否を判断（3.1.1）。→ §7.2。同時に期限切れになるタスク数に比例（QEMU TCG で 1 タスクあたり約 6µs、256 タスクで約 1.5ms）。現状の対象（QEMU、デバイス割り込みは UART のみ）では「T1 の上限案」は入れない。実機で割り込み遅延の要求が出たら再検討する。
- [x] UART 受信割り込み。→ CMSDK UART0 の RX 割り込み（QEMU では IRQ 34）を使用。`Console::has_recv_interrupt()`（既定 false）を追加し、true のコンソールでは、シェルがハンドラで ack し、受信割り込みかポーリング間隔のどちらか早い方で起床する（他アーキはポーリングのまま）。

### Phase 4: プリエンプション
- [x] `context/armv8m.rs`（`context_switch`, `set_stack_pointer`, `set_entry_point`, `set_argument`）。
- [x] 方式 A: PendSV で偽フレームを積み `preempt_trampoline` へ復帰 → `preemption()` → フラグを立てて PendSV を再度 pend → `cpsie i` → PendSV が元フレームへ例外復帰（3.2）。
  - PREEMPT_IRQ ハンドラは `get_current_task(cpu).is_some()` のときだけ「プリエンプション要求」フラグ + PENDSVSET。
  - PendSV は「復帰待ち」と「プリエンプション要求」の 2 フラグを両方処理する（復帰 → 要求が残っていれば偽フレームを積み直す）。捨てるフレームのサイズは EXC_RETURN の FType で決める。
  - 偽フレームへの復帰は FType=1 に書き換えた EXC_RETURN を使う。EXC_RETURN の退避は 2 ワード（8 バイト境界の維持）、偽フレームの xPSR bit 9 は 0。
  - テスト: `cpsie i` と PendSV の間に別 IRQ がプリエンプションを要求するケース、トランポリン中に FP を使うケース。
- [x] 起動時に `FPCCR.LSPEN=0`（lazy stacking 無効、`ASPEN=1` は維持）。
  - **実装時に、FPCCR を設定する箇所と PendSV ハンドラの両方に、次の趣旨のコメントを必ず入れる**:
    「現状は単純化のため lazy stacking を無効化し、例外のたびに FP/MVE レジスタを即時保存している。lazy stacking を有効化する FPU 保存の最適化は今後実施予定。有効化する場合は、PendSV で偽フレームを積む前に FP 命令を実行して元フレームの s0–s15/FPSCR/VPR を確定させる処理が必要（plan/cortex_m55.md §3.2 参照）。」
- [x] プリエンプション 1 回あたりのサイクル数を Phase 0 で確定したカウンタで計測し、方式 B 再検討の要否を判断。あわせて、FP を使わないタスクだけの構成でも割り込み 1 回あたりの拡張フレーム保存コストが乗ること（`context_switch` 後は FPCA=1。3.2）を計測する。→ §7.3。QEMU TCG ではサイクル数を測れない（`-icount` の固定 shift ではシステムカウンタが進まず起動しない）ので、相対値と命令数で評価した。方式 A 固有の追加分（PendSV 2 回とトランポリン）はプリエンプション全体に比べて小さく、方式 B への変更は不要と判断。サイクル数と拡張フレームのコストは実機または FVP で計測する（未）。
- [x] `context_switch` の FP 保存: s16–s31 を無条件保存、FPCA は `Context` に持たせない。FPSCR は保存しない（決定。3.2）。VPR の扱いを決める。→ VPR は caller-saved として `context_switch` では保存しない（例外フレームには含まれる）。LLVM の AAPCS の callee-saved レジスタ（`CSR_AAPCS`: r4–r11, lr, d8–d15）にも VPR は含まれず、コンパイラは関数呼び出しをまたいで VPR を保持しない。FP 保持は新テスト `test_fp_preemption`（M55 と x86 で合格）で確認。
- [x] PSPLIM: `Context::set_stack_limit`（デフォルト no-op）の追加、`context_switch` での切り替え（PSPLIM を 0 → SP 切り替え → 新 PSPLIM）、最初のワーカスレッドの下限設定。スタックをわざとあふれさせて、タスク名つきのログで停止することを確認（3.2）。（タスク ID を表示）
- [x] プリエンプション系テストアプリ（GEDF, PrioritizedRR 等）の QEMU 実行。
- [x] コンテキストスイッチ仕様モデルとの対応を確認し SPEC_TEST.md を更新。→ `context_switch` は他アーキと同じ関数呼び出し型なので、既存の TLA+ モデルの前提（関数呼び出し型の切り替え）に合う。M-profile 固有の部分（プリエンプション IRQ・PendSV・トランポリンの 2 フラグ手順と、スレッドスタック上の例外フレーム）の SPIN モデルを `specification/kernel/src/arch/armv8m/preempt` に追加し、SPEC_TEST.md を更新。性質は「元フレームが復元される」「プリエンプション要求を失わない」「PendSV が正しいサイズのフレームを捨てる」「トランポリンで永久ループしない」。

### Phase 5: 仕上げ
- [x] CI（check / clippy / QEMU スモークテスト）への追加。→ check / clippy と `AWKERNEL_NUM_MAX_CPU=1` の単体テストは `scripts/ci.sh` に追加済み。QEMU スモークテストは `scripts/qemu_smoke_armv8m.sh`（シェルへの入力、`no_preempt` の `test_dag`、`test_rr_dispatch_quantum`、`test_fp_preemption`）を `.github/workflows/rust.yml` から実行。
- [x] mdbook（`awkernel/mdbook/`）にビルド・実行手順を追記。→ ビルド・実行手順は README に追記済み（他アーキと同じ場所）。mdbook に「Single CPU」「Armv8-M (Cortex-M55)」の章を追加し、「Context Switch」に Armv8-M の節を追加。
- [x] ヒープサイズ（`BACKUP_HEAP_SIZE` 等）/ スタックサイズの arch・ボード別設定化（実機の小容量 SRAM を見据えて。`NUM_MAX_CPU` は Phase 1 で対応済み）。→ Armv8-M はボード設定（`kernel/src/arch/armv8m/config.rs`）に `BACKUP_HEAP_SIZE`・`MAX_PRIMARY_HEAP_SIZE`・`THREAD_STACK_SIZE` を置き、ブートスタックと MSP はリンカスクリプトで定義。スレッドのスタックサイズ（全アーキで 2MiB 固定だった）は `awkernel_lib::config::set_thread_stack_size()` で設定可能にした。mps3_an547 の値は変更なし（`test_fp_preemption` はスレッドスタック 4KiB でも動き、512B では STKOF で停止することを確認）。

### Phase 6: panic の unwind 対応（ARM EHABI）
- [x] `unwinding` クレートに ARM EHABI 対応を純 Rust で追加（upstream への PR を目指す。マージまでは fork を git 依存で使用）。→ fork と PR は外部への公開を伴うので行わず、`unwinding` クレートと同じ API（`abi::{_Unwind_Backtrace, _Unwind_GetIP, UnwindContext, UnwindReasonCode}`、`panic::{begin_panic, catch_unwind}`）を持つ独立したクレート `ehabi_unwind` としてリポジトリ内に実装した（依存クレートなし）。upstream する場合は、このクレートを `unwinding` の arm 向け実装として移すことになる。
  - `.ARM.exidx` 探索、コンパクト形式（pr0/pr1/pr2）の命令解釈、`_Unwind_RaiseException` / `_Unwind_Resume` / `_Unwind_Backtrace` / `_Unwind_VRS_*`。
  - EHABI 版 `rust_eh_personality`（std の `gcc.rs` を参考に移植）。
  - `_Unwind_Control_Block` ベースの `begin_panic` / `catch_unwind`。
- [x] リンカスクリプトに `.ARM.exidx` / `.ARM.extab` と `__exidx_start` / `__exidx_end` を追加。→ Phase 2 で追加済み。
- [x] アセンブリ関数（`context_switch`, PendSV, トランポリン, リセットハンドラ）に `.fnstart` / `.cantunwind` / `.fnend`。→ これらに加え、`irq_entry`・`fault_entry`・スレッドの `entry_point`、`ehabi_unwind` 自身のアセンブリ関数にも付けた。
- [x] `kernel/src/nostd.rs` のバックトレースを EHABI で動作確認。→ アドレスのみ表示（`debug` でも addr2line は使わない）。`llvm-addr2line` で `rust_begin_unwind → panic_fmt → テスト → spawn → run_main → run → run_single_cpu → main → kernel_main → reset_handler` と正しく辿れることを確認。
- [x] タスク内 panic、割り込みハンドラ内 panic、プリエンプション中 panic の QEMU テスト。→ `test_panic_unwind`（フレームの Drop、入れ子の `catch_unwind`、callee-saved FP レジスタ、タスク内、割り込みハンドラ内、プリエンプトされた後のタスク内）。M55 と aarch64_virt（`-smp 1`/`-smp 4`）で合格し、スモークテストに追加。このテストで既存の不具合を 1 件見つけて修正（`Task::enqueue`）し、もう 1 件を §8 に記録した。
- [x] panic=abort / unwind をビルド時に選べる feature を整備し、両者のバイナリサイズを記録。→ feature ではなく Makefile の `PANIC=unwind|abort`（既定 unwind、`-C panic` に渡す）で選び、コードは `cfg(panic = "unwind")` で切り替える（panic 戦略は rustflags なので feature にすると不整合を起こし得る）。サイズは §7.4。スモークテストで abort 版の起動も確認。CI で両方を clippy。

### 将来
- **FPU 保存の最適化（lazy stacking の有効化）**: 割り込み応答時間の改善のため実施予定。PendSV での lazy 状態の確定処理を追加し、プリエンプション計測結果と比較する。
- MPU によるスタックガード／カーネル保護、TrustZone Non-secure 実行（Secure ブートスタブの追加。3.6 参照）、実機対応、Helium を使うアプリ。

---

## 5. リスク

| リスク | 内容 | 緩和策 |
|--------|------|--------|
| シングルコア化の波及 | CPU0 除外の前提がスケジューラ各所・テスト・仕様モデルに散在 | Phase 1 を独立 PR にし、std で単一 CPU テストを先に整備 |
| Handler/Thread モード問題 | 割り込み内切り替えの誤りはデッドロックや割り込み喪失として現れ、デバッグが難しい | トランポリン方式を小さく実装し、QEMU gdbstub (`-s -S`) で段階的に検証 |
| panic 隔離の喪失 | タスク panic がカーネル全停止になる | Phase 2〜4 は許容。Phase 6 で EHABI unwinder を実装して解消 |
| ハンドラ内プリエンプション | Cortex-M は例外入口で PRIMASK が立たず、ハンドラ内のロック解放から `voluntary_preemption()` が Handler モードで走り得る | 例外入口スタブで PRIMASK=1（3.2）。Phase 3 で確認項目化 |
| キックによる割り込み増 | シングルコアでは enqueue ごとに T1 が入り得る | 性能のみの問題で動作は壊さない。初期は抑止策 1 のみ入れ、Phase 1 で割り込み回数を計測して抑止策 2・3 の要否を判断（3.1.1） |
| 外部依存 | `awkernel_sync`, `affinity_btree_queue` 等の thumbv8m 対応 | Phase 0 で `cargo check` を通して早期に洗い出す |
| QEMU と実機の差 | QEMU の M-profile はキャッシュ・タイミング・一部 DWT を省略 | 非ゴールとして明示。実機対応は別計画 |

---

## 6. 議論したい点（オープンクエスチョン）

1. ~~シングルコア方式~~ → **決定: S1（CPU0 兼ワーカ）。時刻管理はシングルコアのみ tickless ワンショットタイマで T1/T2/T3 から `timekeep()`、マルチコアは現状維持**（3.1.1）。
2. ~~シングルコア対応の適用範囲~~ → **決定: 全アーキで 1 CPU 対応**。
3. ~~プリエンプション方式~~ → **決定: 方式 A（Thread モードトランポリン）**。細目も決定: 元フレームへの復帰は **PendSV 再利用**（ハンドラはフラグで「入口」と「復帰」を分岐。SVC は使わない）、初期実装では **FP lazy stacking を無効化**（`FPCCR.LSPEN=0`、計測後に有効化を検討）。
4. ~~パニック~~ → **決定: Phase 2〜4 は panic=abort。その後、独立フェーズ（Phase 6）で `unwinding` クレートに ARM EHABI 対応を純 Rust で追加し unwind 化する。** unwind 対応後も panic=abort をビルド時に選べる feature を残す。
5. ~~feature 命名~~ → **決定: `armv8m` + `mps3_an547`**。
6. ~~セキュリティ状態~~ → **決定: 初期は Secure のまま動かす。ただし NS 移行を見据え、カーネルは DDR の IDAU-NS 範囲（0x6000_0000〜）、周辺機器は NS エイリアス（0x4xxx_xxxx）を使い、アドレスはボード設定に集約、EXC_RETURN は固定値で書かない**（3.6）。NS 移行は将来フェーズ。
7. ~~メモリ予算~~ → **決定: 実機の小容量 SRAM を見据え、`NUM_MAX_CPU` をコンパイル時設定可能にする**（3.5）。設定方法も決定: **環境変数 `AWKERNEL_NUM_MAX_CPU`**（未指定時 512、M55 は Makefile で 1 を渡す）。
8. ~~awkernel_sync の変更~~ → **決定: ローカルの `/home/ytakano/program/rust/awkernel_sync` の `feature/armv8m` ブランチで実装**（2026-11-30 実装済み・未コミット）。`armv8m` feature を追加し、割り込み制御を PRIMASK（`mrs primask` / `cpsid i` / `cpsie i`）で実装。thumbv8m.main-none-eabihf でビルド・clippy 通過、MCS ロックが `ldaex`/`stlex`、spin hint が `yield` になることを逆アセンブルで確認。awkernel 側は開発中 `[patch]` 等でこのブランチを参照し、最終的に tier4/awkernel_sync へ PR。
9. **レビュー反映（2026-11-30）で追加した決定**: ハンドラ内は PRIMASK=1（3.2）、PendSV は「復帰待ち」「プリエンプション要求」の 2 フラグ管理（3.2）、キックは pend のみ・初期は毎回 pend で抑止策 1 だけ入れ、抑止策 2・3 は計測後に判断（3.1.1）、T2 はアトミック待機プリミティブ（3.1.1）、FPSCR は `context_switch` で保存しない（3.2）、スタックリミットは MSPLIM を Phase 2、PSPLIM を Phase 4 で導入（3.2）。**未決**: 時刻源とワンショットタイマの割り当て（3.4、Phase 0 で確定）、T1 の上限案を入れるか（3.1.1、Phase 3 の計測後に判断）。
10. **2 回目のレビュー反映（2026-11-30）**: RR クォンタムはディスパッチ点でアームする（3.1.1）、`timekeep()` は返り値 0 / 極小値でタイマに 0 を渡さず再実行する（3.1.1）、armv8m 用 IRQ ディスパッチと `run_main` の割り込み許可 cfg を Phase 3 に追加、偽フレームのアラインメント・スタック消費・FP 即時保存コスト・FPSCR の制約・スタブ境界でのネストの記述を修正（3.2）、`NUM_MAX_CPU` の渡し忘れガードと S1 で意味が変わるテスト（3.5）、Phase 1 を 3 PR に分割。

---

## 7. 計測結果（2026-11-30, QEMU 8.2.2 `mps3-an547`）

QEMU TCG はサイクル精度がなく、時刻（システムカウンタ）はホストの実時間に従う。値はホストの性能と負荷に依存するので、絶対値ではなく比率・スケーリングとして読む。`-icount` は、固定 shift ではシステムカウンタが進まず起動しない（`shift=auto` は起動するが、命令数と時間の対応が一定でない）ので使わなかった。計測用の計装（呼び出し回数・所要時間のカウンタと計測アプリ）はコミットしていない。

### 7.1 キックの回数と空振り（抑止策 2・3 の要否）

空振り = その `timekeep()` でタスクの起床も RR の回転も起きなかったもの（タイマの再設定だけのものを含む）。

| ワークロード | 抑止前 | 抑止後 |
|---|---|---|
| アイドル 1 秒（サービスのみ） | キック 122、pend 62（全て空振り） | 判定 61、pend 38（期限を早める再設定。必要なもの） |
| チャネル往復 FIFO（4 組 × 2,000 往復） | 914ms、キック 16,025、T1-kick 16,016（空振り 16,012） | 224ms、pend 3 |
| チャネル往復 RR（同上） | 1,599ms、キック 16,161、ディスパッチ点の `timekeep()` 16,059（ほぼ全て空振り） | 475ms、pend 46、ディスパッチ点 1 |
| 16 タスクの周期 sleep × 100 回 | キック 3,284（pend 1,675） | 判定 1,630、pend 2 |

- 抑止前は、チャネル往復でキックが実行時間の約 25%（FIFO）、キックとディスパッチ点の `timekeep()` が約 60%（RR）を占めた。
- RR の回転 1 回につき約 0.7 回の pend が残る（回転後の新しいタスクのクォンタムを設定するため。必要なもの）。

### 7.2 T1（`timekeep()`）の所要時間

同じ時刻に期限切れになるタスク数 n を変えて、1 回の `timekeep()` で処理したハンドラ数の最大と、その所要時間を計測した。

| n | 1 | 4 | 16 | 64 | 256 |
|---|---|---|---|---|---|
| 所要時間（µs） | 52〜102 | 83〜104 | 315〜755 | 424〜463 | 1,525〜1,599 |

- 期限切れのタスク 1 つあたり約 6µs（TCG）で、n に比例する。割り込み禁止時間の上限は、同時に期限切れになるタスク数で決まる。
- 期限切れがない T1 や、キックの T1 は 15〜30µs（TCG）。

### 7.3 プリエンプションのコスト

2 つの RR タスクのビジーループで、どちらのループも実行されていない時間（ギャップ）を計測した。ギャップの前後で実行中のタスクが入れ替わったものを「切り替え」、同じタスクのままのものを「割り込みのみ」とした。

| | 回数（2 秒） | p50 | p90 | p99 |
|---|---|---|---|---|
| 切り替え（T1 → 回転要求 → PendSV → トランポリン → `preemption()` → `context_switch` → PendSV → 元フレーム） | 510 | 172µs | 209µs | 293µs |
| 割り込みのみ（タスク 1 つ） | 4,096 | 2.3µs | 3.8µs | 17µs |

- 切り替え 1 回は、素の割り込みの約 75 倍。うち T1（`timekeep()`）が約 50µs で、残りの大半は `preemption()` 内のスケジューラ処理（Rust）。
- 方式 A 固有の追加分は、PendSV 2 回（スタブ 17 命令 + `armv8m_pendsv` 61 命令、静的な数）とトランポリン（17 命令）に、例外の出入り 2 回分。全体に比べて小さく、方式 B に変えても大きな改善は見込めないので、方式 A を維持する。
- FP 拡張フレーム: `context_switch` 後は FPCA=1 なので、FP を使わないタスクでも以後の例外で拡張フレーム（基本フレーム 8 ワード + s0–s15, FPSCR, VPR で 26 ワード）が即時保存される。基本フレームより 1 回の出入りで 18 ワードの保存・復元が増える。ハードウェアによるスタッキングは TCG の時間にも命令数にも正しく現れないので、実機または FVP で計測する（未）。

### 7.4 panic=unwind のサイズ（参考）

ダミーの `rust_eh_personality`・`_Unwind_Resume`・`__aeabi_unwind_cpp_pr0/1/2` を一時的に定義し、`-C panic=unwind`（`-Zbuild-std` で core/alloc も含む）でビルドした。アンワインダ本体は含まない。

| セクション | abort | unwind | 差 |
|---|---|---|---|
| `.text` | 697,654 | 824,080 | +126,426（+18.1%） |
| `.rodata` | 57,936 | 60,043 | +2,107 |
| `.ARM.extab` | 0 | 69,808 | +69,808 |
| `.ARM.exidx` | 32 | 12,768 | +12,736（約 1,600 関数） |
| `.data` | 34,228 | 34,228 | 0 |
| ROM 合計（上記の和） | 789,850 | 1,000,927 | +211,077（+26.7%） |

Phase 6 の実装後（`ehabi_unwind` を含む実際のビルド）:

| セクション | abort | unwind |
|---|---|---|
| `.text` | 697,142 | 835,784 |
| `.rodata` | 58,172 | 60,595 |
| `.ARM.extab` | 0 | 70,844 |
| `.ARM.exidx` | 32 | 13,128 |
| `.data` | 34,232 | 34,228 |
| 合計 | 789,578 | 1,014,579（+225,001、+28.5%） |

アンワインダと personality のシンボルは合計約 6KB で、増加の大半は巻き戻し表とランディングパッド。小容量の実機では `PANIC=abort` を選ぶ。

---

## 8. 既知の問題（2026-11-30）

### 8.1 panic の後、上位のタスクがビジーな RR タスクをプリエンプトできない（解決済み）

`test_panic_unwind` で見つかった。アンワインダではなく、タスクの panic の扱いの問題（AArch64 / x86_64 でも起きる）。

- 現象: panic を捕捉した後、sleep から起きた PrioritizedFIFO のタスク（テスト本体）が、ビジーな PrioritizedRR のタスクをプリエンプトしない。
- 原因: panic ハンドラが呼ぶ `panicking()` は、panic が捕捉されるかどうかが分かる前に、実行中のタスクのスケジューラ種別を Panicked（最低優先度）に変える。
  - タスクが自分で `catch_unwind` した panic（テストの drops / fp registers のケース）でも、そのタスクは Panicked のまま残り、以後の wake は Panicked スケジューラに入るので、ビジーな RR タスクがいる間は走れない。
  - 割り込みハンドラ内の panic でも、割り込まれただけのタスクが Panicked になる。
  - 直接の確認: 直接コンソールに出す計装で、テスト本体（タスク 1）の wake が一度も起きない（Panicked スケジューラに入っている）こと、テスト本体の `panicked()` が true で種別が Panicked であることを確認した。
- 修正（`32f4a620`）:
  - `panicking()` は元の種別を保存し、`awkernel_lib::unwind::catch_unwind` が panic を捕捉したときにフックで元に戻す。panic した文脈が続かない箇所（executor、割り込みディスパッチャ、スタック確保）は、フックを呼ばない `catch_unwind_raw` を使う。
  - 割り込みディスパッチャはハンドラ実行中を記録し（`interrupt::is_handling_irq()`）、`panicking()` はその間は何もしない。
  - あわせて、panic したタスクを元のスケジューラに再投入して `unreachable!()` になる問題も修正した（`53796f39`、`Task::enqueue`）。
- 確認: `test_panic_unwind` に「自分で捕捉したタスクが Panicked にならない」項目を追加し、ビジータスクの自動終了（回避策）を外した。テスト本体がビジータスクをプリエンプトして止める。QEMU mps3-an547、aarch64_virt（`-smp 1`/`-smp 4`）で全項目合格。スモークテストに含む。

### 8.2 x86_64: プールのスレッド上のタスクの panic で制御がスタック上へ飛ぶ（未解決、Cortex-M55 計画の範囲外）

- 現象: x86_64（`-smp 1`/`-smp 4`）で `test_panic_unwind` の task のケースが進まない。panic ハンドラの `stack_trace()`（`unwinding` クレートの `_Unwind_Backtrace`）で 4 フレームを出力した後に止まる。止まった時点の RIP は `0x100001fe310` で、ブートスレッドのスタック領域（テスト本体の panic 時の RSP は `0x100001ff7xx`）を指し、RSP はヒープ上のスレッドスタック（`0x410047a1000`）。
- 経緯: §8.1 の修正前から、x86_64 では「プリエンプトされたタスクの panic」のケースで止まっていた。§8.1 の修正でテスト本体が降格されなくなった結果、panic するタスクがプールのスレッドで動くようになり、より早いケースで現れるようになった。
- 切り分け済み: panic ハンドラの unwind 中を割り込み禁止にしても止まる（プリエンプションが直接の原因ではない）。スレッドスタックを 8MiB にしても止まる（スタック不足ではない）。M55（`ehabi_unwind`）と aarch64（`unwinding`）では起きない。
- 再現: `make x86_64 RELEASE=1 OPT="--release --features test_panic_unwind"` を `-smp 1` で起動。
- 調査の候補: x86_64 の割り込み文脈で保存されたコンテキストへの、スレッド文脈（`panicking()` の `preemption()`）からの切り替え、プールのスレッドの入口（`entry_point`）の CFI。
