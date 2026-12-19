; SPDX-License-Identifier: AGPL-3.0-only
; Adapted from jaws/SliderUpDownFix.jss of ExactSlider, https://github.com/Nick6489/ExactSlider
;
; Lets JAWS speak the new value of a slider in the editor of Tonal Alloy.
;
; On Up Arrow and Down Arrow, JAWS speaks a slider at once, from what it remembers, and so
; the value before the key. On Left, Right, Page Up and Page Down it waits for two tenths of
; a second first. This gives Up and Down the same wait. Nothing else changes.
;
; The file has the name of the program, Tonal Alloy Editor.exe, so JAWS uses it there only.
; README.md says how to install it.

Include "HjConst.jsh"

Void Function SayLineUnit (int unitMovement, optional int bMoved)
; 0 means that JAWS does not know the kind of window, so it asks the slider itself and
; remembers the answer
if IsPCCursor ()
&& !GetWindowSubTypeCode (GetCurrentWindow ())
&& IsSliderControl (GetObjectSubTypeCode (SOURCE_CACHED_DATA))
then
	Delay (2)
	SayWord ()
	return
EndIf
SayLineUnit (unitMovement, bMoved)
EndFunction
