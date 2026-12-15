import Lean
import TifflzwProofs

open Lean

run_cmd
  let env ← getEnv
  let modName := `TifflzwProofs.Lzw
  let some idx := env.getModuleIdx? modName | throwError "Missing module {modName}"
  let allowed := #[`propext, `Classical.choice, `Quot.sound]
  let mut named := 0
  let mut checked := 0
  -- Filter by origin, so private helpers and declarations outside the namespace
  -- are audited too. Even unused definitions must pass the dependency check.
  for (name, decl) in env.constants.toList do
    unless env.getModuleIdxFor? name == some idx do continue
    checked := checked + 1
    match decl with
    | .axiomInfo _ => throwError "Custom axiom {name}"
    | .thmInfo _ =>
      if (privateToUserName name).getPrefix == modName then
        named := named + 1
    | _ => pure ()
    for ax in (← collectAxioms name) do
      unless allowed.contains ax do
        throwError "{name} depends on forbidden axiom {ax}"
  if named == 0 then throwError "No named theorems found in {modName}"
  logInfo m!"Checked {checked} declarations including {named} named theorems in {modName}."
