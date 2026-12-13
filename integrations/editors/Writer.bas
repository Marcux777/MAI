Option Explicit

Sub MaiInsert
    Dim group As String, cursor As Object
    group = InputBox("Chaves separadas por vírgula ou bib para a bibliografia")
    If Not MaiGroup(group) Then Exit Sub
    cursor = ThisComponent.CurrentController.ViewCursor
    If Not cursor.isCollapsed() Then Exit Sub
    cursor.Text.insertString(cursor, "[[mai:" & group & "]]", False)
End Sub

Sub MaiList
    Dim keys As String, resultDoc As Object
    keys = MaiWriterApply(ThisComponent, "", False)
    If keys = "" Then
        MsgBox "Confira as citações e o marcador final [[mai:bib]]."
        Exit Sub
    End If
    resultDoc = StarDesktop.loadComponentFromURL("private:factory/swriter", "_blank", 0, Array())
    resultDoc.Text.String = keys
End Sub

Sub MaiUpdate
    MaiWriterFile False
End Sub

Sub MaiFinish
    If MsgBox("Remover marcadores? Use apenas em uma cópia.", 36) = 6 Then MaiWriterFile True
End Sub

Sub MaiWriterFile(ByVal finish As Boolean)
    On Error GoTo Failed
    Dim picker As Object, files As Object, path As String, reader As Object, data As String, doc As Object
    doc = ThisComponent
    picker = CreateUnoService("com.sun.star.ui.dialogs.FilePicker")
    picker.setTitle("Resposta UTF-8 do mai-cite")
    If picker.execute() <> 1 Then Exit Sub
    path = picker.getFiles()(0)
    If Left(path, 8) <> "file:///" Then GoTo Failed
    files = CreateUnoService("com.sun.star.ucb.SimpleFileAccess")
    If files.getSize(path) > 262145 Then GoTo Failed
    reader = CreateUnoService("com.sun.star.io.TextInputStream")
    reader.setInputStream(files.openFileRead(path))
    reader.setEncoding("UTF-8")
    data = reader.readString(Array(), False)
    reader.closeInput()
    If Len(data) = 0 Then GoTo Failed
    If MaiWriterApply(doc, data, finish) = "" Then GoTo Failed
    Exit Sub
Failed:
    MsgBox "Confira a resposta, os marcadores e a cópia do documento. Se houve alteração parcial, desfaça."
End Sub

Function MaiWriterApply(doc As Object, ByVal data As String, ByVal finish As Boolean) As String
    Dim search As Object, fields As Object, i As Long, count As Long, keys As String
    Dim values(200) As String, group As String, lines As Variant, manager As Object
    MaiWriterApply = ""
    search = doc.createSearchDescriptor()
    search.SearchCaseSensitive = True
    search.SearchString = "[[mai:"
    count = doc.findAll(search).getCount()
    If count < 2 Or count > 201 Then Exit Function
    search.SearchRegularExpression = True
    search.SearchString = "\[\[mai:.*?\]\]"
    fields = doc.findAll(search)
    If fields.getCount() <> count Then Exit Function
    If data <> "" Then
        data = Replace(data, Chr(13) & Chr(10), Chr(10))
        If Right(data, 1) = Chr(10) Then data = Left(data, Len(data)-1)
        lines = Split(data, Chr(10))
        If UBound(lines) <> count Then Exit Function
        If lines(0) <> "MAI1" Then Exit Function
    End If
    For i = 0 To count - 1
        If Not EqualUnoObjects(fields.getByIndex(i).Text, doc.Text) Then Exit Function
        group = MaiKey(fields.getByIndex(i).String)
        If group = "" Then Exit Function
        If (i = count - 1) <> (group = "bib") Then Exit Function
        If group <> "bib" Then
            If keys <> "" Then keys = keys & Chr(10)
            keys = keys & group
        End If
        If data <> "" Then
            values(i) = MaiValue(group, lines(i + 1), finish)
            If values(i) = "" Then Exit Function
        End If
    Next i
    If data <> "" Then
        manager = doc.getUndoManager()
        manager.enterUndoContext("MAI")
        On Error GoTo Failed
        For i = count - 1 To 0 Step -1
            fields.getByIndex(i).String = values(i)
        Next i
        manager.leaveUndoContext()
    End If
    MaiWriterApply = keys
    Exit Function
Failed:
    manager.leaveUndoContext()
End Function
