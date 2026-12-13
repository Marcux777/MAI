Option Explicit

Public Function MaiGroup(ByVal group As String) As Boolean
    Dim parts As Variant, i As Long, j As Long, k As Long, token As String
    MaiGroup = False
    If group = "bib" Then
        MaiGroup = True
        Exit Function
    End If
    If Len(group) < 1 Or Len(group) > 10049 Then Exit Function
    parts = Split(group, ",")
    If UBound(parts) > 49 Then Exit Function
    For i = 0 To UBound(parts)
        token = parts(i)
        If Len(token) < 1 Or Len(token) > 200 Or token = "bib" Then Exit Function
        For j = 1 To Len(token)
            If InStr(1, "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789:_-", Mid(token, j, 1), 0) = 0 Then Exit Function
        Next j
        For k = 0 To i - 1
            If parts(k) = token Then Exit Function
        Next k
    Next i
    MaiGroup = True
End Function

Public Function MaiKey(ByVal marker As String) As String
    Dim raw As String, sep As Long, group As String
    MaiKey = ""
    If Left(marker, 6) <> "[[mai:" Or Right(marker, 2) <> "]]" Then Exit Function
    raw = Mid(marker, 7, Len(marker) - 8)
    If InStr(raw, "[[") Or InStr(raw, Chr(10)) Or InStr(raw, Chr(13)) Then Exit Function
    sep = InStr(raw, "|")
    group = raw
    If sep > 0 Then
        If InStr(sep + 1, raw, "|") > 0 Then Exit Function
        group = Left(raw, sep - 1)
    End If
    If MaiGroup(group) Then MaiKey = group
End Function

Public Function MaiValue(ByVal group As String, ByVal lineText As String, ByVal finish As Boolean) As String
    Dim value As String, i As Long, n As Long
    MaiValue = ""
    If Left(lineText, Len(group) + 1) <> group & "|" Then Exit Function
    value = Mid(lineText, Len(group) + 2)
    If Len(Trim(value)) = 0 Or InStr(value, "[[") Or InStr(value, "]]") Or InStr(value, "|") Then Exit Function
    If group <> "bib" And InStr(value, Chr(182)) Then Exit Function
    For i = 1 To Len(value)
        n = Asc(Mid(value, i, 1))
        If (n >= 0 And n < 32) Or (n >= 127 And n <= 159) Then Exit Function
    Next i
    If finish Then
        MaiValue = Replace(value, Chr(182), Chr(13))
    Else
        MaiValue = "[[mai:" & group & "|" & value & " ]]"
    End If
End Function
