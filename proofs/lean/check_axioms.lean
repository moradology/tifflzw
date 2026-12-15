import Lean
import TifflzwProofs

open Lean

run_cmd
  let modules := #[`TifflzwProofs.Lzw]
  let env ← getEnv
  let indices ← modules.mapM fun m => do
    let some idx := env.getModuleIdx? m | throwError "Missing proof module {m}"
    pure idx
  let allowed := #[`propext, `Classical.choice, `Quot.sound]
  let mut declarations : Array Name := #[]
  let mut named : Nat := 0
  for (name, decl) in env.constants.toList do
    let some idx := env.getModuleIdxFor? name | continue
    unless indices.contains idx do continue
    match decl with
    | .axiomInfo _ => throwError "Custom axiom declaration {name}"
    -- Include definitions, opaque constants, theorems and generated declarations.
    | _ => declarations := declarations.push name
  let mut seen := #[]
  for name in declarations.qsort Name.lt do
    let deps ← collectAxioms name
    for ax in deps do
      unless allowed.contains ax do throwError "{name} depends on forbidden axiom {ax}"
      unless seen.contains ax do seen := seen.push ax
    let some (.thmInfo _) := env.find? name | continue
    let userName := privateToUserName name
    if modules.contains userName.getPrefix then
      named := named + 1
      logInfo m!"{userName}: {deps}"
  if named != 15 then
    throwError "Expected 15 named theorems in TifflzwProofs.Lzw, found {named}"
  logInfo m!"Checked {declarations.size} declarations, including {named} named theorems."
  logInfo m!"Axiom dependencies: {seen.qsort Name.lt}"
