Option Explicit

Public Sub MaiInsert()
    Dim group As String
    group = InputBox("Chaves separadas por virgula ou bib para a bibliografia")
    If Not MaiGroup(group) Then Exit Sub
    If Selection.Type <> wdSelectionIP Or Selection.StoryType <> wdMainTextStory Then Exit Sub
    Selection.TypeText "[[mai:" & group & "]]"
End Sub

Public Sub MaiList()
    Dim keys As String, resultDoc As Document
    keys = MaiWordApply(ActiveDocument, "", False)
    If keys = "" Then
        MsgBox "Confira as citacoes e o marcador final [[mai:bib]]."
        Exit Sub
    End If
    Set resultDoc = Documents.Add
    resultDoc.Content.Text = keys
End Sub

Public Sub MaiUpdate()
    MaiWordFile False
End Sub

Public Sub MaiFinish()
    If MsgBox("Remover marcadores? Use apenas em uma copia.", vbYesNo) = vbYes Then MaiWordFile True
End Sub

Private Sub MaiWordFile(ByVal finish As Boolean)
    On Error GoTo Failed
    Dim doc As Document, reader As Object, data As String, path As String
    Set doc = ActiveDocument
    With Application.FileDialog(msoFileDialogFilePicker)
        .AllowMultiSelect = False
        .Title = "Resposta UTF-8 do mai-cite"
        If .Show <> -1 Then Exit Sub
        path = .SelectedItems(1)
    End With
    If Mid$(path, 2, 2) <> ":\" Then GoTo Failed
    If FileLen(path) > 262145 Then GoTo Failed
    Set reader = CreateObject("ADODB.Stream")
    reader.Type = 2
    reader.Charset = "utf-8"
    reader.Open
    reader.LoadFromFile path
    data = reader.ReadText
    reader.Close
    If Len(data) = 0 Then GoTo Failed
    If MaiWordApply(doc, data, finish) = "" Then GoTo Failed
    Exit Sub
Failed:
    MsgBox "Confira a resposta e os marcadores. Se houve alteracao parcial, desfaca."
End Sub

Private Function MaiLocate(ByVal target As Range, ByVal needle As String) As Boolean
    With target.Find
        .ClearFormatting
        .Text = needle
        .Forward = True
        .Wrap = wdFindStop
        .Format = False
        .MatchCase = True
        .MatchWildcards = False
        .MatchWholeWord = False
        .MatchSoundsLike = False
        .MatchAllWordForms = False
        MaiLocate = .Execute
    End With
End Function

Private Function MaiWordApply(ByVal doc As Document, ByVal data As String, ByVal finish As Boolean) As String
    Dim target As Range, fields(200) As Range, values(200) As String
    Dim lines As Variant, count As Long, i As Long, first As Long, keys As String, group As String
    If doc.TrackRevisions Or doc.ProtectionType <> wdNoProtection Then Exit Function
    If data <> "" Then
        data = Replace(data, vbCrLf, vbLf)
        If Right$(data, 1) = vbLf Then data = Left$(data, Len(data)-1)
        lines = Split(data, vbLf)
        If lines(0) <> "MAI1" Then Exit Function
    End If
    Set target = doc.Content
    Do While MaiLocate(target, "[[mai:")
        If count > 200 Or group = "bib" Then Exit Function
        first = target.Start
        target.SetRange target.End, doc.Content.End
        If Not MaiLocate(target, "]]") Then Exit Function
        Set fields(count) = doc.Range(first, target.End)
        If fields(count).Fields.Count > 0 Or fields(count).ContentControls.Count > 0 Then Exit Function
        group = MaiKey(fields(count).Text)
        If group = "" Then Exit Function
        If group <> "bib" Then
            If keys <> "" Then keys = keys & vbCr
            keys = keys & group
        End If
        If data <> "" Then
            If UBound(lines) < count + 1 Then Exit Function
            values(count) = MaiValue(group, lines(count+1), finish)
            If values(count) = "" Then Exit Function
        End If
        count = count + 1
        target.SetRange target.End, doc.Content.End
    Loop
    If count < 2 Or group <> "bib" Then Exit Function
    If data <> "" Then
        If UBound(lines) <> count Then Exit Function
        Application.UndoRecord.StartCustomRecord "MAI"
        On Error GoTo Failed
        For i = count - 1 To 0 Step -1
            fields(i).Text = values(i)
        Next i
        Application.UndoRecord.EndCustomRecord
    End If
    MaiWordApply = keys
    Exit Function
Failed:
    Application.UndoRecord.EndCustomRecord
End Function
