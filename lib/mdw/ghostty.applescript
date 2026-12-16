on run argv
  set mode to item 1 of argv
  set mdwPath to item 2 of argv
  set filePath to item 3 of argv
  set workDir to item 4 of argv
  set myTty to item 5 of argv
  set envList to {}
  if (count of argv) > 5 then set envList to items 6 thru -1 of argv
  tell application "Ghostty"
    set cfg to new surface configuration
    set command of cfg to (quoted form of mdwPath) & " " & (quoted form of filePath)
    set initial working directory of cfg to workDir
    set environment variables of cfg to envList
    if mode is "window" then
      new window with configuration cfg
      return "opened in a new window"
    end if
    set target to missing value
    if myTty is not "" and myTty is not "not a tty" then
      repeat with t in terminals
        if tty of t is myTty then
          set target to t
          exit repeat
        end if
      end repeat
    end if
    if target is missing value then set target to focused terminal of selected tab of front window
    split target direction right with configuration cfg
    return "opened in a split"
  end tell
end run
