# Awkernel Cortex-M55 小容量メモリ（192KB）対応計画（草案）

- 作成日: 2026-12-11
- 状態: 草案（議論用）
- 対象: Cortex-M55。コード・データ・スタック・ヒープを合わせて **1 つの 192KB のメモリ**に置く。
- 検証環境: QEMU `mps3-an547` の ITCM（0x0000_0000）を 192KB に制限した擬似ボード。
- 前提: `plan/cortex_m55.md` の Phase 0〜6 が完了したブランチ `feat/cortex-m55`。

以下、KB は 1,024 バイト。

---

## 0. 決定事項（2026-12-11）

- **メモリ**: コードを含めて 1 つの 192KB の領域（ROM/RAM の分割なし）。
- **panic**: `abort`（メッセージは表示する）。unwind は使わない。`immediate-abort` も使わない（メッセージが出ないため）。
- **プリエンプション**: 残す（`no_preempt` にはしない）。
- **シェル**: BLisp を使わない簡易シェル。シェルは feature `shell_blisp` で切り替える。有効なら今の BLisp シェル（挙動は変えない）、無効なら簡易シェル。BLisp シェルを使う構成では、簡易シェルは使えない（コンパイルもされない）（§3.4）。
- **スケジューラ**: EDF と PrioritizedRR のみ。PrioritizedFIFO と LLFT は外す（§3.3）。
- **スレッド数**: 既定値は `MAX_THREADS = 8`（スタック 4KB × 8 = 32KB）。ボード設定で変えられるようにし、アプリのタスク構成に合わせて調整する（§3.6）。
- **`SIZE_FIRST`**: 既定にはせず、オプションのままにする。既定では panic の発生位置と `{:?}` の出力を残す（§3.2）。
- **ボード**: 未定（後で決める）。本計画では、QEMU 上の擬似ボードを仮称 `mps3_an547_small` として記述する（§3.1）。
- **システムタスクの優先度**: FIFO を外した構成では、システムタスクを RR の 30〜31（main は 31、他は 30）に置き、アプリの RR は 0〜29 に限る（§3.3）。

---

## 1. ゴール / 非ゴール

### ゴール
1. 擬似ボード（feature 仮称 `mps3_an547_small`）で、カーネル・簡易シェル・アプリが 192KB に収まり、スモークテスト（簡易シェルの起動と入力、`test_rr_dispatch_quantum`、`test_fp_preemption`、`test_dag`）に合格する。
2. 容量の超過はリンク時にエラーにする。実行時のヒープとスタックのピークは `mem_stats` で計測し、CI でしきい値を確認する。
3. カーネル側（コード、静的領域、スタック、カーネルが使うヒープ）を約 91KB に収め、アプリ用に 100KB 以上を残す（§4）。
4. 既存アーキと既存ボード（`mps3_an547` を含む）の挙動と既定値を変えない。新しく feature で外せるようにする機能（`net`、`shell_blisp` など）は、既存の構成では既定で有効にする。

### 非ゴール
- 実機対応（フラッシュからのロード、ROM/RAM 分割時の .data コピーを含む）。実機の計画で扱う。
- 小容量構成での panic=unwind（`test_panic_unwind` は対象外）。
- 小容量構成でのネットワーク、BLisp、ディスプレイ。
- MPU、FP の lazy stacking（`plan/cortex_m55.md` の「将来」のまま）。

---

## 2. 現状調査で判明した論点

計測値は §8。

| # | 論点 | 現状 | 影響 |
|---|------|------|------|
| A | **最適化設定** | release は opt-level=3、LTO なし、codegen-units=16。 | イメージ 769KB。opt-level=z + LTO だけで 371KB、最小構成では 83KB（§8.3）。 |
| B | **BLisp シェル** | `awkernel_shell` は BLisp と num_bigint に依存。 | コード 111KB。ヒープは常駐 58KB、初期化時のピーク 138KB。ブートスタック 8.9KB。 |
| C | **ネットワーク** | smoltcp は `awkernel_lib` の必須依存で、feature で外せない。`awkernel_async_lib::net`、`awkernel_services::network_service`、シェルの `ifconfig`/`netdump` からも使われる（PCIe の NIC ドライバは armv8m ではビルドされない）。 | コード 72KB。`net::port_alloc::PORT_ALLOC`（ポートのビットマップ 4 つ）が .data に 32KB。 |
| D | **バッファードロガー** | `queue_size: 4096`。`RingQ::new` が `Option<ChannelData<String>>`（24B）を起動時に 4,096 個確保する。 | ヒープ 96KB。 |
| E | **TLSF の管理領域** | FLLEN=28 / SLLEN=64（最大 8GiB のブロック向け）を primary と backup の 2 つ持つ。 | .bss 14.5KB。 |
| F | **スタックとアライメント** | MSP 64KB、ブート 2MB、スレッド 2MB。スレッドスタックは PAGESIZE（4KB）境界、ヒープ先頭も `ALIGN(4096)`。 | 実際の使用量は MSP ≤1.1KB、ブート ≤2.2KB、スレッド ≤1.4KB（opt-level=z、§8.4）。小さいヒープではアライメントによる断片化が大きい。 |
| G | **バックアップヒープ** | 64MB。panic=abort の panic ハンドラはヒープを使わずに直接出力する（`kernel/src/nostd.rs`）。 | 小容量構成ではバックアップヒープは不要で、領域を分けると断片化が増えるだけ。 |
| H | **使わないスケジューラと DAG** | すべてのスケジューラと DAG の基盤は、アプリが使わなくてもリンクされる。`PRIORITY_LIST` を走査する処理（`get_next_task` など）が全スケジューラを参照するため。各スケジューラの static は `get_priority()` で `PRIORITY_LIST` への登録を const 評価で検査しているので、外すときはモジュールごと cfg で外す必要がある。PrioritizedFIFO は、カーネルの main タスク、サービス（ロガー、network、display）、シェル、`test_rr_dispatch_quantum` が使っている（`dag.rs` の参照はテストコードのみ）。LLFT の参照は `awkernel_async_lib` の中（`scheduler.rs`、`task.rs`、`llft.rs`）に閉じている。 | FIFO と LLFT を外すと約 5.5KB 減る（§8.6）。DAG の基盤は使わなければ約 3KB、使えば 20KB。 |
| I | **スレッド数と確保の失敗** | プリエンプトされたタスクはスレッド（スタック）を 1 本持ち続ける。RR は同じ優先度のタスクもプリエンプトするので、最悪で「プリエンプトされ得るタスクの数」だけスレッドが必要。スレッド数に上限はない。`allocate_stack` はメモリ不足の panic を `catch_unwind` で捕まえる前提で書かれているが、panic=abort では `catch_unwind_raw` が `Ok(f())` なので捕まえられない。 | 小容量構成では、メモリ不足でスレッドを作れないとシステムが止まる。 |
| J | **ベクタテーブル** | 外部 IRQ 128 本分（1,984B）。`PREEMPT_IRQ = 126`、`WAKEUP_IRQ = 127` が最上位の番号にあるため、表を短くできない。 | 最大 1.5KB の無駄。 |
| K | **ビルドのパス文字列** | panic の発生位置に、ツールチェーンや crates.io の絶対パス（1 本 100〜150 文字）が埋め込まれる。 | .rodata のうち約 2KB がパス文字列。 |
| L | **EDF の実装** | EDF は、マルチコア向けの `ClusteredScheduler<Edf>` で実装されている。待ち行列は CPU の affinity 付きの `AffinityBTreeQueue` で、キーは `(締め切り, 起床時刻)`。締め切りが同じなら起床順（FIFO）。1 CPU では affinity は常に `{0}` なので、この仕組みは使われない。 | カーネル本体の .text で最大の構成要素（8.7KB。§8.7）。 |

---

## 3. 主要な設計判断

### 3.1 メモリ配置（擬似ボード）

- **新しいボード feature `mps3_an547_small`（仮称）**。`armv8m` を含み、周辺機器の設定は `mps3_an547` と同じ。ボード設定（`kernel/src/arch/armv8m/config.rs`）をボード別に分け、サイズの値だけを変える。
- リンカスクリプト `kernel/ld/armv8m-mps3-an547-small.lds`:
  - `MEMORY { MEM (rwx) : ORIGIN = 0x00000000, LENGTH = 192K }`（ITCM。ITCM はデータアクセスも可能）。
  - 配置の順: `.vectors`、`.text`、`.rodata`、`.ARM.ex*`、`.data`、`.bss`、`.stack`（MSP、ブートスタック）、ヒープ（残りすべて）。
  - 0x0 は Non-secure 側のアドレス（エイリアス）なので、`plan/cortex_m55.md` §3.6 の方針に合う。
  - 容量を超えると `region 'MEM' overflowed` のリンクエラーになる。メモリサイズはこのファイルの 1 箇所で定義する。
  - `__heap_start` は `ALIGN(8)` にする。
- QEMU の `-kernel` は ELF の各セグメントを直接読み込むので、.data のコピーは要らない（現状と同じ）。
- `build.rs` で、ボード feature に応じてリンカスクリプトを選ぶ。
- cargo のエイリアス（`armv8m_small`、`check_armv8m_small`、`clippy_armv8m_small`）と、Makefile のターゲット（`armv8m-small`、`qemu-mps3-an547-small`、`debug-mps3-an547-small`）を追加する。

### 3.2 ビルド設定

- **サイズ優先のビルド設定 `release-small`** をワークスペースの `Cargo.toml` に追加する。`inherits = "release"` とし、`opt-level = "z"`、`lto = "fat"`、`codegen-units = 1` を指定する。他の構成の release は変えない。
  - 小容量ボードはこの設定だけに対応する。debug ビルドは 192KB に入らない（Raspberry Pi で `RELEASE=1` が必須なのと同じ扱い）。
  - opt-level は z（s より 12KB 小さい。§8.3）。QEMU TCG ではサイクル数を測れないので、性能への影響は `plan/cortex_m55.md` §7 と同じく相対値で確認する。問題があれば、crate ごとに opt-level を上書きして対処する。
- **panic=abort に固定する**。小容量ボードで `panic = "unwind"` のときは `compile_error!` にする。Makefile の `PANIC` は、このボードでは既定値を abort にする。
- **診断情報とサイズ**:
  - 既定では、panic のメッセージと発生位置を残す。`--remap-path-prefix` でツールチェーンと crates.io のパスを短くする（約 1〜2KB 減る見込み。要計測）。
  - オプション `SIZE_FIRST=1` で `-Zlocation-detail=none`（6KB 減）と `-Zfmt-debug=none`（2KB 減）を加える。
    - `-Zlocation-detail=none` の副作用: `Location`（ファイル名、行、列）が記録されなくなり、ファイル名は `<redacted>`、行と列は 0 になる。影響は panic のメッセージだけではない。`log` crate（0.4.35）は `__private_api::loc()` で `Location::caller()` を使うので、WARN と ERROR のログ（`format_msg` が `file:line` を付ける）からも位置が消える。
    - `-Zfmt-debug=none` の副作用: `{:?}` が何も出力しなくなる。panic ハンドラの `task = {task:?}`、`unwrap()` の `Err` の値、ログ中の `{:?}` が空になる。シェルのタスク一覧（`print_tasks`）は状態を `{:?}` で出しているので、状態の欄も空になる。簡易シェルの出力には `{:?}` を使わない（状態は `as_str()` などで文字列にする）。
    - いずれも診断情報が減るので、既定にはしない。
- **log の最大レベル**を、`log` crate の feature でコンパイル時に制限できるようにする。小容量ボードの既定は info 以上（debug と trace を削除）。warn 以上にすると 1.2KB、log を完全に無効にすると 5.5KB 減るが、ログがすべて消えるので既定にはしない。

### 3.3 機能を feature で外せるようにする

| feature | 対象 | 効果 | 既存構成 | 小容量ボード |
|---|---|---|---|---|
| `net` | smoltcp、`awkernel_lib::net`（`PORT_ALLOC` を含む）、`awkernel_async_lib::net`、network service、シェルの `ifconfig`/`netdump`、`test_network` | コード 72KB、.data 32KB | 有効 | 無効 |
| `shell_blisp` | 有効なら BLisp シェル（BLisp と num_bigint を含む）、無効なら簡易シェル（§3.4） | コード 111KB、ヒープ 58〜138KB | 有効 | 無効 |
| `display` | display service | 小 | 有効 | 無効 |
| `sched_fifo` | PrioritizedFIFO | FIFO と LLFT を合わせて約 5.5KB（§8.6） | 有効 | 無効 |
| `sched_llft` | LLFT（`ClusteredScheduler<LeastLatestFinish>`） | （同上） | 有効 | 無効 |
| `dag` | `awkernel_async_lib::dag` | 使わなければ約 3KB、使えば 20KB | 有効 | アプリ次第 |

- feature は kernel → userland → services → shell の順に伝える（`test_*` の feature の流れと同じ）。小容量ボードではこれらを有効にしない。
- 既存構成では有効、小容量ボードでは無効にする方法: userland から services への依存を `default-features = false` にし、既存のプラットフォーム feature（`x86`、`aarch64`、`raspi`、`raspi5`、`aarch64_virt`、`rv32`、`rv64`、`mps3_an547`、`std`）がそれぞれ `shell_blisp`、`net`、`display` を有効にする。`mps3_an547_small` は有効にしない（`armv8m` には入れない）。`userland_extern_template` も同様にする。
- 優先度: `net` と `shell_blisp` は外さないと入らないので必須。`sched_fifo` と `sched_llft` は決定事項（§0）。`dag` はアプリ次第。

#### スケジューラを EDF と PrioritizedRR に絞る

- 小容量ボードに残すのは、EDF（`ClusteredScheduler<Edf>`。1 CPU でも `affinity_btree_queue` を使う）、PrioritizedRR、Panicked。
  - Panicked は、panic=abort では実行時にタスクが入らない（abort の panic ハンドラは `panicking()` を呼ばない）。ただし約 0.5KB と小さいので、まずは残す。外すなら `cfg(panic = "unwind")` で外す（任意）。
- FIFO と LLFT を外すとき、次をまとめて cfg で外す（§2 論点 H の const 評価の検査があるため、一部だけ外すとコンパイルエラーになる）:
  - `SchedulerType` の variant、`equals()`、`cpu_set()`、`is_clustered()`
  - `PRIORITY_LIST` の要素（配列の長さも変わる）
  - `get_scheduler()` の分岐とモジュール本体
  - `task.rs` の affinity の正規化と優先度の設定
- 外したスケジューラを指定したタスクを spawn しようとした場合は、コンパイルエラーにする（実行時のフォールバックはしない）。
- 残るスケジューラの順序（EDF > RR > Panicked）は変わらないので、スケジューラと時刻管理の仕様モデルへの影響はない。
- **システムタスクのスケジューラ**: カーネルとサービスのタスクは、今は PrioritizedFIFO で spawn している。`awkernel_async_lib` にシステムタスク用のスケジューラを返す関数（仮称 `scheduler::system_task(level)`）を置き、各所から呼ぶようにする。
  - `sched_fifo` が有効なとき（既存構成）は、今と同じ FIFO を返す（main は FIFO(31)、他は FIFO(0)）。
  - 無効なときは RR の上位 2 レベルを返す（main は RR(31)、ロガー、シェル、その他のサービスは RR(30)）。アプリが使う RR の優先度は 0〜29 とし、文書にする。
  - 今の FIFO は RR より常に上位なので、システムタスクは EDF にだけプリエンプトされる。RR の上位 2 レベルに置いても、アプリの RR タスク（0〜29）と EDF タスクとの上下関係は変わらない。違いは、同じレベルのシステムタスク同士が RR のクォンタムで交代することだけ（どれもほとんどブロックしているので影響は小さい）。
- **`test_rr_dispatch_quantum`**: 「RR 以外の上位タスク C の実行中に RR タスクを 2 つ enqueue し、C がブロックしたら RR タスクがクォンタムで交代する」というシナリオで、C に FIFO を使っている。C を EDF タスクに変える。EDF も RR より上位なので、シナリオは変わらない。全構成（x86_64 / aarch64_virt の `-smp 1`/`-smp 4`、M55）で合格することを確認する。
- `test_prioritized_fifo`、`test_llft` などは、小容量ボードでは対象外。

#### （追加の削減候補）1 CPU 専用の EDF

- 1 CPU 専用の単純な EDF スケジューラを用意し、小容量ボードでは `ClusteredScheduler<Edf>` の代わりに使う（論点 L）。
- 効果の見込み: 今の EDF の .text 8.7KB が 2〜3KB になり、約 5〜6KB 減る（見積もり。実装後に計測する）。
  - `AffinityBTreeQueue` のコードはリンクされなくなる。ただし `CpuSet` は `affinity_btree_queue::CpuMask` なので、crate への依存は残る。
- 選び方:
  - feature（仮称 `sched_edf_single_cpu`）で選び、小容量ボードだけで有効にする。
  - 既存の 1 CPU 構成（`mps3_an547` など）は今の実装のまま（既存ボードの挙動を変えない）。
  - `NUM_MAX_CPU > 1` でこの feature を有効にした場合は、const の assert でコンパイルエラーにする。
  - 将来、すべての `NUM_MAX_CPU == 1` の構成に広げるかは、同等性を確認した後に決める。
- 今の EDF と同じ振る舞いにする:
  - 締め切りの計算は `Edf::ready_priority`（DAG のタスクは `calculate_and_update_dag_deadline`）を共有し、2 つの実装に分けない。
  - 並び順は `(締め切り, 起床時刻)` とし、同じキーなら FIFO にする（今の待ち行列の通し番号と同じ）。
  - 優先度の情報（`update_priority_info(priority, MAX_TASK_PRIORITY - ordering_time)`）と `update_absolute_deadline` は同じ値で更新する。スケジューラの種類をまたぐプリエンプションの判定（`Task::should_preempt`）を変えないため。
  - プリエンプションの判定（`invoke_preemption`）は 1 CPU 用に単純化する。実行中のタスクとだけ比べ、必要なら `push_preemption_pending` と自 CPU への要求を出す。`GLOBAL_WAKE_GET_MUTEX` の扱いは今と同じにする。
  - `SchedulerType::EDF(deadline, cpu_set)` の API は変えない（1 CPU では `cpu_set` は正規化されて `{0}` になる）。
  - `get_next_task` は、Clustered のスケジューラを `PRIORITY_LIST` の先頭で特別扱いしている（`is_clustered()`）。1 CPU 専用 EDF をどちらとして扱うかを、実装時に整理する。
- 待ち行列のデータ構造: 締め切り順に並べた `VecDeque`（二分探索で挿入位置を探す）を第一候補にする。1 CPU の小さな構成ではタスク数が少ないので、挿入の O(n) は問題にならない。最悪の処理時間もタスク数で抑えられる。`BinaryHeap` や `BTreeMap` とは、コードサイズを比べて決める。
- 検証:
  - EDF の仕様モデルはない（SPEC_TEST.md のスケジューラのモデルは PrioritizedFIFO のみ）。そのため、テストで同等性を確認する。
  - ホストの単体テスト（std、`AWKERNEL_NUM_MAX_CPU=1`）: 締め切り順、同じ締め切りでの FIFO、プリエンプションの判定、DAG の締め切りの経路。
  - QEMU: `test_dag` と `test_edf` を小容量ボードで実行する。同じアプリを `mps3_an547`（今の EDF）でも実行し、ディスパッチの順序がログ上で一致することを確認する。

### 3.4 簡易シェル

- **feature `shell_blisp` で、BLisp シェルと簡易シェルを切り替える**（`awkernel_shell` の feature `blisp` に対応）。
  - 有効: 今の BLisp シェル。挙動（入力の解釈、出力、起動時のメッセージ）は変えない。簡易シェルのコードはコンパイルされない。
  - 無効: 簡易シェル。BLisp と num_bigint はリンクされない。
  - 1 つの feature の有無で切り替えるので、両方が有効になる組み合わせは存在しない（排他的な feature の組を作らない）。cargo の feature 統一で `shell_blisp` がどこかで有効になると、小容量ボードでは容量超過のリンクエラーになり、気づける。
- crate の構成: `awkernel_shell` の中を、共通部分、`blisp` モジュール（`cfg(feature = "blisp")`）、`simple` モジュール（`cfg(not(feature = "blisp"))`）に分ける。
  - 共通部分: 行編集（既存のコンソールループ。受信割り込みとポーリング、バックスペース、エコー）と、受信割り込みの登録。
  - 各コマンドの中身（タスク一覧、割り込みハンドラの一覧など）は普通の関数として共通部分に置き、BLisp の FFI と簡易シェルのコマンド表の両方から呼ぶ。BLisp シェルの出力の形式は変えない。
- 簡易シェルのコマンド表: `&[Command { name, help, run: fn(&[&str]) }]`。空白で区切り、先頭をコマンド名とする。
  - 行編集: 既存のコンソールループ（受信割り込みとポーリング、バックスペース、エコー）をそのまま使う。
  - コマンド表: `&[Command { name, help, run: fn(&[&str]) }]`。空白で区切り、先頭をコマンド名とする。
- コマンド:
  - `help`
  - `task`（稼働時間、プリエンプション回数、実行中のタスク。既存の `TaskFfi` の中身を関数として流用）
  - `interrupt`（割り込みハンドラの一覧）
  - `uptime`
  - `mem`（`mem_stats` が有効なとき。ヒープの使用量とピーク、スタックの最大使用量、スレッド数）
  - `ifconfig`、`netdump`（`net` が有効なとき）
  - `reboot`（armv8m の `Power` は未実装なので、AIRCR.SYSRESETREQ で実装するかは任意）
- `perf` feature の `perf` コマンドは、簡易シェルにも用意するかを実装時に決める（任意）。
- 目標: コード 4KB 以内。行バッファは固定長（128B）とし、超えた入力は捨てる。コマンドの実行中はなるべくヒープを確保しない。
- スモークテスト: BLisp シェルの構成（`mps3_an547`）の boot ケースは今のまま（`(* 12345 6789)`）。小容量ボードの boot ケースは `uptime` などを送り、`Uptime:` の出力を確認する。
- 簡易シェルはホストでも試せるようにする（std で `shell_blisp` を無効にした構成。`make run-std` の変形）。

### 3.5 RAM の設定（ボード設定）

- スタック: MSP 2KB、ブート 4KB、スレッド 4KB（実測は MSP ≤1.1KB、ブート ≤2.2KB、スレッド ≤1.4KB）。あふれた場合は MSPLIM/PSPLIM で検出し、タスク ID を表示して止まる。簡易シェルを入れた後に測り直す。
- スレッドスタックのアライメントをアーキごとの定数にする。armv8m は 8B（MMU がなく、PSPLIM の下位 3 ビットは常に 0 のため）。他アーキは PAGESIZE のまま。
- TLSF の FLLEN/SLLEN をアーキまたはボードごとの定数にする。
  - 小容量ボード: FLLEN=14（32bit では最大ブロックが 16 << 14 = 256KB で、ヒープ全体より大きい）。SLLEN は 16 か 32（大きなブロックでの内部断片化が約 6% か約 3%）を計測して決める。
  - rlsf の制約（`SLLEN` は `SLBitmap` のビット数以下）も確認する。
  - 管理領域は 1〜2KB になる見込み。
- バックアップヒープは使わない（論点 G）。`Talloc` がバックアップなし（サイズ 0）で動くか確認し、必要なら対応する。
- ロガーの `queue_size` をボード設定にする（小容量ボードは 16〜32 件）。メッセージは 1 件ごとに `String` を確保するので、最悪でも数 KB で収まる。将来は固定長（1〜2KB）のバイト列のリングバッファにすると、メッセージごとの確保がなくなる。
  - キューが小さいと、一度に多くのログが出たときに捨てられる（§8.5 で、32 件のときにテスト結果の行が欠けた）。今は捨てた件数を数えているだけで、どこにも表示していない。捨てた後に「N 件捨てた」と 1 行出力するようにし、スモークテストでは結果の行が欠けないようにキューの長さを決める。

### 3.6 スレッド数の上限と確保の失敗（論点 I）

- **ボード設定に `MAX_THREADS = N` を置き、起動時に N 本のスレッド（スタック 4KB）を確保してプールに入れる。それ以上は作らない。**
  - 起動時にまとめて確保するので、確保のタイミングが確定的になり、断片化も起きない。
  - プールが空のときは、既存の「スレッドを作れなかった」経路（`preempt.rs`: 実行中のタスクが続き、`next.enqueue()` する）に入る。このときプリエンプションは、実行中のタスクが yield またはブロックするまで遅れる（優先度逆転）。
  - 設計指針として「N ≥ 同時にプリエンプトされ得るタスクの数」を文書にする。プールが空になったら warn を 1 回出し、回数を `mem_stats` に記録する。
  - N の既定値は 8（決定事項。§0）。

#### N の見積もり

- スレッドが必要になるのは、タスクが poll の途中でプリエンプトされたときだけ。プリエンプトされたタスクは、再開されるまでそのスレッドを持ち続ける。
  - 使用中のスレッドは「実行中の 1 本（最初はブートスタック）」と「プリエンプトされているタスクの数」の合計。
  - したがって、ヒープから確保する本数 N は、同時にプリエンプトされているタスクの最大数になる。
- 1 CPU では、プリエンプトされたタスクは実行可能キューに戻る。そのため、それより優先度の低いタスクは走り始められず、プリエンプトされたタスクは優先度の順に並ぶ。
  - 優先度の差によるプリエンプション: 1 つの優先度につき最大 1 個。EDF はタスクごとに締め切りが違うので、EDF タスク 1 個が 1 つの優先度に当たる。
  - RR のクォンタムによる交代: 同じ優先度で await せずに CPU を使い続ける RR タスクは、すべてプリエンプトされ得る。
  - 最悪の場合は T − 1（T はタスクの数。ロガーとシェルの 2 個を含む）。
- 実測（§8.2、§8.4。作られたスレッドの数）:
  - `test_rr_dispatch_quantum`: 2
  - `test_fp_preemption`: 4（同じ優先度の RR タスク 4 個と、それより上位のロガー）
  - `test_dag`: 1（EDF タスクが 5 個あるが、poll が短く重ならない）
  - `test_panic_unwind`: 2
- N が足りないとき:
  - 上位タスクへの切り替えは、実行中のタスクの今の poll が終わるまで遅れる。遅れの上限は最長の poll の時間で、こまめに await するタスクなら小さい。
  - RR のクォンタムによる交代はできなくなる。await せずに回り続ける RR タスクがいると、同じ優先度の他のタスクは止まる。そのようなタスクの数は N に含める。
  - 失敗するたびに、PendSV、トランポリン、`preemption()` の処理時間がかかる。warn の出力は回数を制限する。
- メモリの上限: スタック 4KB × N を、アプリ用の 101KB（§4）から割り当てる。N=8 なら 32KB、12 なら 48KB、16 なら 64KB。`test_dag` 程度のアプリ（コード約 56KB、ヒープ約 12KB）なら、残りは約 33KB で N≈8 が上限。スタックを 2〜3KB に減らせば、本数はほぼ倍にできる。ただし、スタックの使用量は実測で最大 1.4KB だが、アプリの poll の深さで変わるので、`mem_stats` で確認してから減らす。
- `mem_stats` で「同時にプリエンプトされていたタスクの最大数」を記録し、アプリごとに N を調整できるようにする。
- **`allocate_stack` で panic を使わない**。TLSF を直接呼び、null を `Err` として返す。panic=unwind の構成でも、返す値は今と同じ `Err`。
- 仕様モデル: プリエンプションのモデル（`specification/`）が「スレッドを作れずプリエンプションを見送る」経路を扱っているか確認する。扱っていなければ追加し、SPEC_TEST.md を更新する。

### 3.7 計測（`mem_stats` feature、既定では無効）

- ヒープ: `GlobalAlloc` の中で、使用量、ピーク、確保の件数を数える（単一 CPU ではアトミック変数で足りる）。
- スタックの最大使用量: ブートスタックと MSP は起動時に、スレッドスタックは確保時に既知のパターンで塗りつぶし、未使用の部分を走査して求める。
- スレッドの数と、プリエンプションを見送った回数。
- 簡易シェルの `mem` コマンドと、テストから呼べる関数で公開する。
- サイズ報告スクリプト（`scripts/size_report.sh`）: `rust-size` の結果と crate ごとの内訳を出し、カーネルのイメージが予算を超えたら失敗にする。
- 本計画の §8 の計測に使った一時的な計測コード（コミットしていない）を原型にする。

### 3.8 （任意）ベクタテーブル

- `PREEMPT_IRQ` と `WAKEUP_IRQ` を、AN547 で使われていない若い番号に移し、ベクタテーブルを「使う IRQ の最大番号 + 16」本に縮める。最大で 1.5KB 減る。
- AN547 の IRQ 割り当てを確認する必要がある。優先度は低い。

---

## 4. 予算（192KB）

| 区分 | 予算 | 根拠 |
|---|---|---|
| カーネルのイメージ（.vectors、.text、.rodata、.data。簡易シェルを含む） | 78KB | 最小構成の 83KB（§8.3）から、FIFO と LLFT で 5.5KB（§8.6）、DAG で 3KB 減らし、簡易シェルで 4KB 増える（見積もり） |
| .bss | 3KB | 現在 5.3KB。TLSF の管理領域を 1 つにして小さくする |
| MSP | 2KB | 実測 ≤1.1KB |
| ブートスタック | 4KB | 実測 ≤2.2KB |
| カーネルが使うヒープ | 4KB | 実測 2.9KB に、シェルとロガーの分を加える |
| **カーネル側の合計** | **91KB** | |
| **アプリ用** | **101KB** | アプリのコード、アプリのヒープ、スレッドスタック 4KB × N |
| └ スレッドスタック（N = 8） | 32KB | 起動時に確保（§3.6） |
| └ アプリのコードとヒープ | 69KB | |

- `SIZE_FIRST=1` を指定するとアプリ用は約 109KB（コードとヒープに 77KB）になる。
- 1 CPU 専用の EDF（§3.3）は、この予算には含めていない。実現すれば、アプリ用がさらに約 5〜6KB 増える。
- 例: `test_dag` を 192KB の 1 領域で動かすと（§8.4。スケジューラは外さず、サイズ優先のフラグも使わない設定）、イメージ 153KB、使えるヒープ 26KB に対しピーク 15.3KB で、すでに収まっている。

---

## 5. フェーズ計画

### Phase S0: 擬似ボード、ビルド設定、計測
- [ ] `mps3_an547_small` feature、ボード設定、リンカスクリプト、`build.rs` の分岐、cargo のエイリアス、Makefile のターゲット（§3.1）。
- [ ] `release-small` のビルド設定、panic=abort の固定、`--remap-path-prefix`、`SIZE_FIRST` オプション（§3.2）。
- [ ] スタックとヒープのサイズをボード設定に置く（MSP 2KB、ブート 4KB、スレッド 4KB）。
- [ ] `mem_stats` feature とサイズ報告スクリプト（§3.7）。
- 完了条件: BLisp と net が残っているので、リンクは容量超過で失敗する。その超過量を基準値として記録する。

### Phase S1: 機能を feature で外す、簡易シェル
- [ ] `net` feature（`awkernel_lib`、`awkernel_async_lib`、services、shell、`test_network`）。smoltcp を optional な依存にする。
- [ ] `shell_blisp` feature による BLisp シェルと簡易シェルの切り替え、簡易シェルの実装（§3.4）。BLisp シェルの挙動は変えない。
- [ ] `display` feature。
- [ ] 他アーキで、既定の構成と、各 feature を無効にした構成（例: std で `shell_blisp` と `net` を無効）の check と clippy を通す。
- 完了条件: 小容量ボードが 192KB でリンクでき、起動して簡易シェルにコマンドを入力できる。

### Phase S2: RAM の設定と、メモリが足りないときの動作
- [ ] スレッドスタックのアライメント、TLSF の FLLEN/SLLEN、バックアップヒープなし、ヒープ先頭のアライメント、ロガーのキューの長さ（§3.5）。
- [ ] `MAX_THREADS` とスレッドの事前確保、`allocate_stack` で panic を使わない、プリエンプションを見送ったときの warn と回数の記録（§3.6）。
- [ ] 仕様モデルの確認と、必要なら追加（§3.6）。
- [ ] テスト: プリエンプトされ得るタスクを N より多く作り、見送りが起きても止まらず、全タスクが進むこと。
- 完了条件: `test_rr_dispatch_quantum`、`test_fp_preemption`、`test_dag` が小容量ボードで合格し、`mem_stats` のピークが §4 の予算内に収まる。

### Phase S3: スケジューラを絞る、コードサイズの追加削減
- [ ] システムタスク用のスケジューラを返す関数を導入し、カーネル、サービス、シェルの spawn をそれに置き換える（既存構成の挙動は変えない）。
- [ ] `test_rr_dispatch_quantum` のタスク C を EDF に変え、全構成で合格することを確認する。
- [ ] `sched_fifo` と `sched_llft` の feature 化（§3.3）。
- [ ] `dag` の feature 化（予算とアプリ次第）。
- [ ] （任意）1 CPU 専用の EDF（§3.3）。ホストの単体テストと、`mps3_an547` との同等性の確認を含む。
- [ ] log の最大レベルの制限（§3.2）。
- [ ] （任意）ベクタテーブルの縮小（§3.8）。
- 完了条件: カーネル側が §4 の予算（91KB）に収まる。

### Phase S4: CI と文書
- [ ] スモークテスト（`scripts/qemu_smoke_armv8m.sh` に小容量ボードのケースを追加）: 簡易シェル、`test_rr_dispatch_quantum`、`test_fp_preemption`、`test_dag`。各ケースの最後に `mem_stats` を出力し、しきい値を確認する。
- [ ] サイズ予算の確認（サイズ報告スクリプト）、小容量ボードの check と clippy を CI（`scripts/ci.sh`、`.github/workflows/rust.yml`）に追加。
- [ ] mdbook の Armv8-M の章に、小容量ボード、メモリ配置、予算、設定項目を追記。README と CLAUDE.md のコマンドも更新。
- [ ] `plan/cortex_m55.md` の「将来」から本計画にリンク。

### PR の分け方（案）
1. ビルド設定、擬似ボード、`mem_stats`（S0）
2. `net` feature（S1）
3. 簡易シェルと `shell_blisp` feature（S1）
4. RAM の設定とスレッドプール（S2）
5. スケジューラと DAG の feature 化（S3）
6. CI と文書（S4）

---

## 6. リスク

| リスク | 内容 | 緩和策 |
|---|---|---|
| feature 化の影響が広い | `net` は 4 crate とテストにまたがる。cfg の組み合わせごとにビルドが壊れやすい。 | 代表的な組み合わせ（小容量ボード、std で `shell_blisp` と `net` を無効）の check と clippy を CI に入れる。 |
| opt-level=z による性能低下 | QEMU TCG ではサイクル数を測れない。 | `plan/cortex_m55.md` §7 と同じ相対値で比べる。必要なら crate ごとに opt-level を上書きする。PendSV とコンテキストスイッチはアセンブリなので影響を受けない。 |
| スタック 4KB で足りるか | 実測は 2.2KB 以下だが、panic ハンドラやフォールトハンドラでの書式化、ログの書式化など、深い経路はまだ測っていない。 | MSPLIM/PSPLIM で検出する。全テストで `mem_stats` を取り、panic とフォールトのケースも測る。 |
| スレッド不足でプリエンプションを見送る | 優先度逆転になる。 | N の設計指針、warn と回数の記録、専用のテスト（§3.6）。 |
| EDF の実装が 2 つになる | 1 CPU 専用の EDF と今の EDF とで、振る舞いが食い違う。 | 締め切りの計算と優先度の情報の更新を共有する。同等性のテスト（§3.3）を CI に入れる。 |
| ヒープの断片化 | 小さいヒープで確保と解放を長時間繰り返す。 | TLSF を使う。スタックは事前確保する。長時間動かしてピークと空き容量を観察する。 |
| 実行時の容量超過 | リンク時には検出できない。 | `mem_stats` のしきい値を CI で確認する。メモリ不足時は abort で停止し、メッセージを出す。 |

---

## 7. オープンクエスチョン

1. ボード（feature の名前を含む）。後で決める。それまでは仮称 `mps3_an547_small` とする。

---

## 8. 計測結果（2026-12-11、QEMU 8.2.2 `mps3-an547`）

一時的な計測コード（`GlobalAlloc` でのカウントと、スタックの塗りつぶし）を入れたスクラッチのコピーで計測した。計測コードはコミットしていない。ヒープのピークにはスレッドスタック（4KB 境界の 4KB）を含む。

### 8.1 現状のサイズ（`make armv8m RELEASE=1 PANIC=abort`）

| セクション | バイト | 主な中身 |
|---|---|---|
| `.vectors` | 1,984 | 例外 16 本と外部 IRQ 128 本 |
| `.text` | 693,334 | |
| `.rodata` | 58,140 | |
| `.data` | 34,236 | `PORT_ALLOC` 32,848 |
| `.bss` | 15,192 | `TALLOC` 14,840 |
| `.stack` | 2,162,688 | MSP 64KB、ブート 2MB |

opt-level=z + LTO でビルドしたときの .text（295,732B）の内訳: BLisp と num_bigint が 111,330B（37.6%）、ネットワーク（smoltcp と `awkernel_lib::net`）が 72,218B（24.4%）、`awkernel_async_lib` のその他が 33,390B、その他が 44,276B。

### 8.2 現状の設定での実行時の使用量（opt-level=3）

- カーネルとサービス（シェルの起動前）: ヒープ 6.1KB（49 件）、ブートスタック 5.4KB。
- バッファードロガーのリングキュー: 98,304B（起動時に確保）。
- BLisp シェル: 常駐分を含めたヒープは 64KB（1,048 件）、初期化時のピークは 137,912B。ブートスタック 8.9KB。
- MSP は 1.5KB 以下。スレッドスタックは最大 2.3KB（`test_fp_preemption`）。
- `test_dag` は、シェルのみの構成よりヒープを約 8KB 多く使う。

### 8.3 コードサイズを減らす手段の効果

最小構成（シェル、ネットワーク、ディスプレイなし。`test_*` なし。プリエンプションあり）。値はイメージサイズ（.vectors + .text + .rodata + .data）。「+」の行は、上の行の設定に重ねたもの。

| 構成 | イメージ |
|---|---|
| 現状（opt-level=3、シェルとネットワーク込み） | 769KB |
| 同上を opt-level=z + LTO にしたもの | 371KB |
| 最小構成、opt-level=s + LTO | 94KB |
| 最小構成、opt-level=z + LTO | 83KB |
| + `-Zlocation-detail=none` | 77KB |
| + `-Zfmt-debug=none` | 75KB |
| + `-C panic=immediate-abort`（不採用） | 67KB |
| + log を warn 以上に制限 | 66KB |
| （参考）log を完全に無効化 | 62KB |
| （参考）`no_preempt`（不採用） | 51KB |
| （参考）panic=unwind（opt-level=z と比べて。不採用） | 110KB（+27KB） |

- `test_dag` を入れると、`immediate-abort` まで重ねても 120KB（DAG 本体 20KB、pubsub 9KB、アプリ本体 5KB）。
- .rodata の文字列は約 7.5KB で、そのうち約 2.2KB がパス文字列。

### 8.4 すべてを 192KB の 1 領域（ITCM）に置いて動かした結果

設定: 最小構成、ロガーのキュー 32 件、TLSF は FLLEN=16 / SLLEN=32、バックアップヒープ 2KB、ブートスタック 4KB、MSP 2KB、スレッドスタック 4KB、opt-level=z + LTO、panic=abort（位置と `{:?}` の出力は残す）。スケジューラは外していない。

| ケース | イメージ | 使えるヒープ | ヒープのピーク | ブートスタック | MSP | スレッドスタック最大 |
|---|---|---|---|---|---|---|
| 起動のみ | 83KB | 96KB | 2.9KB | 1.0KB | 0.8KB | – |
| `test_rr_dispatch_quantum` | 86KB | 93KB | 12.1KB（2 本を含む） | 1.3KB | 0.8KB | 1.2KB |
| `test_fp_preemption` | 85KB | 94KB | 20.3KB（4 本を含む） | 1.5KB | 0.8KB | 1.4KB |
| `test_dag` | 153KB | 26KB | 15.3KB（1 本を含む） | 2.2KB | 1.1KB | 1.3KB |

- 3 つのテストはすべて合格（RR は `[OK]`、FP は 40/40、DAG は `value=13 in reactor_node4` を出力）。STKOF やフォールトは起きなかった。
- .data は 1.4KB、.bss は 5.3KB。

### 8.5 （参考）panic=unwind の場合

§8.4 と同じ設定で panic=unwind にした。イメージには `.ARM.extab` と `.ARM.exidx` を含む。

| ケース | abort | unwind | 差 |
|---|---|---|---|
| 起動のみ | 83KB | 110KB | +27KB（+33%） |
| `test_rr_dispatch_quantum` | 86KB | 115KB | +29KB |
| `test_fp_preemption` | 85KB | 113KB | +28KB |
| `test_dag` | 153KB | 203KB | +50KB（+33%）。192KB にリンクできない |
| `test_panic_unwind` | – | 117KB | 192KB で 8 項目すべて合格 |

- 増加量はコード全体の約 33% で、カーネルにもアプリにも同じ割合でかかる。`test_dag` の場合、増加分の内訳はランディングパッド（.text）23KB、`.ARM.extab` 22KB、`.ARM.exidx` 6KB。
- RAM 側の増加: `test_panic_unwind` では、割り込みハンドラ内の panic を MSP 上で巻き戻すので、MSP の使用量が 1.7KB になる（2KB の割り当てに対して余裕がない）。ブートスタックは 2.8KB、スレッドスタックは 2.0KB。unwind の panic ハンドラはヒープを使うので、バックアップヒープも必要になる。
- ロガーのキューが 32 件だと、`test_panic_unwind` の 8 項目のうち 2 項目の `[OK]` が出力されなかった。バックトレースの出力が一度に多く、キューがあふれて捨てられたため（256 件にすると 8 項目すべて出力された）。§3.5 のロガーの項を参照。
- 予算への影響: カーネルのイメージが約 104KB、MSP が 4KB になり、カーネル側の合計は約 120KB になる。アプリ用は約 70KB に減り、しかもアプリのコードも 33% 増える。

### 8.6 スケジューラを EDF と PrioritizedRR に絞った場合

§8.4 と同じ設定で、`PRIORITY_LIST` から PrioritizedFIFO と LLFT を外し、カーネルの main タスクを RR(31)、ロガーを RR(30) に変えた（スクラッチのコピーでの仮の変更）。

| ケース | 全スケジューラ | EDF + RR | 差 |
|---|---|---|---|
| 起動のみ | 84,610B | 79,110B | −5.5KB |
| `test_fp_preemption` | 87,044B | 81,308B | −5.6KB |
| `test_dag` | 156,430B | 150,428B | −5.9KB |

- 両テストとも合格し（FP は 40/40、DAG は `value=13 in reactor_node4` を出力）、FIFO と LLFT のシンボルはバイナリに残らなかった。
- 実行時の使用量はほぼ変わらない（ブートスタック ≤2.3KB、MSP ≤1.0KB、スレッドスタック ≤1.4KB）。

### 8.7 カーネル本体の内訳

§8.6 の構成（EDF と RR のみ、ロガーあり、シェルなし、panic=abort、opt-level=z + LTO、`SIZE_FIRST` なし）から計測用の監視タスクを外し、起動のみで計測した。

| セクション | サイズ |
|---|---|
| `.vectors` | 1,984B |
| `.text` | 62,936B |
| `.rodata` | 11,502B |
| `.data` | 788B |
| **イメージ合計** | **77,226B（75.4KB）** |
| `.bss` | 4,768B（計測用の約 0.8KB を含む） |

.text の内訳（シンボル名で分類。LTO によるインライン展開があるので概算）:

| 構成要素 | .text |
|---|---|
| タスク管理（`run_main`、spawn など） | 10.2KB |
| EDF（`ClusteredScheduler<Edf>` と `AffinityBTreeQueue`） | 8.7KB |
| プリエンプション（PendSV、トランポリン、スレッド） | 5.7KB |
| 時刻管理（timekeeper、sleep） | 5.3KB |
| 書式化（`core::fmt`） | 4.1KB |
| PrioritizedRR | 3.0KB |
| タイマと遅延 | 2.9KB |
| 起動と main | 2.8KB |
| BTreeMap など | 2.6KB |
| ロガー | 1.9KB |
| その他 | 14.1KB |

- 予算（§4）の構成にすると、簡易シェル（約 +4KB）と DAG を外す分（−1〜3KB。分類の仕方で幅がある）で、イメージは約 77〜78KB になる見込み。
