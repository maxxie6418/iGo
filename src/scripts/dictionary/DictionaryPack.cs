// Compiled only by Build-Dictionary.ps1 using PowerShell's built-in .NET references.
using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.VisualBasic.FileIO;

public static class DictionaryPack
{
    private readonly struct Key
    {
        public readonly byte[] Name;
        public readonly int Offset;
        public readonly ushort Length;
        public Key(string name, int offset, ushort length)
        {
            Name = Encoding.UTF8.GetBytes(name);
            if (Name.Length > byte.MaxValue) throw new InvalidDataException("Oversized headword.");
            Offset = offset;
            Length = length;
        }
    }

    public static string Build(string csv, string gzip, string output)
    {
        // File format and key ordering must match src/core/src/dictionary.rs.
        using var data = new MemoryStream();
        var keys = new List<Key>();
        void Save(string[] fields, HashSet<string> names)
        {
            foreach (string value in fields)
                if (value.IndexOfAny(new[] {'\r', '\n', '\t', '\0'}) >= 0)
                    throw new InvalidDataException("Invalid field separator.");
            var row = Encoding.UTF8.GetBytes(string.Join('\t', fields));
            foreach (string key in names)
                keys.Add(new Key(key, checked((int)data.Length), checked((ushort)row.Length)));
            data.Write(row);
        }

        int en = 0;
        using (var source = new TextFieldParser(csv, new UTF8Encoding(false, true)))
        {
            source.TrimWhiteSpace = false;
            source.SetDelimiters(",");
            if (string.Join(",", source.ReadFields()) !=
                "word,phonetic,definition,translation,pos,collins,oxford,tag,bnc,frq,exchange,detail,audio")
                throw new InvalidDataException("Unknown ECDICT header.");
            while (!source.EndOfData)
            {
                var fields = source.ReadFields();
                if (fields.Length != 13) throw new InvalidDataException("Unknown ECDICT record.");
                int frequency = int.Parse(fields[9], System.Globalization.CultureInfo.InvariantCulture);
                if (frequency <= 0 || frequency > 30000) continue;
                var names = new HashSet<string> { "e" + Normalize(fields[0]) };
                foreach (string form in fields[10].Split('/'))
                    if (form.Length > 2 && form[1] == ':' && "spdirt3".Contains(form[0]))
                        names.Add("f" + Normalize(form.Substring(2)));
                Save(fields, names);
                en++;
            }
            if (en != 26964) throw new InvalidDataException("Incomplete ECDICT snapshot.");
        }

        var header = new StringBuilder();
        int zh = 0;
        using (var input = new GZipStream(File.OpenRead(gzip), CompressionMode.Decompress))
        using (var source = new StreamReader(input, new UTF8Encoding(false, true)))
        {
            var pattern = new Regex(@"^(\S+) (\S+) \[(.*?)\] /(.+)/$");
            string line;
            while ((line = source.ReadLine()) != null)
            {
                if (line.StartsWith("#")) { header.Append(line.TrimEnd()).Append('\n'); continue; }
                if (line.Length == 0) continue;
                Match match = pattern.Match(line);
                if (!match.Success) throw new InvalidDataException("Unknown CC-CEDICT record.");
                var f = match.Groups;
                Save(new[] {f[1].Value, f[2].Value, f[3].Value, f[4].Value}, new HashSet<string> {
                    "c" + Normalize(f[1].Value), "c" + Normalize(f[2].Value)
                });
                zh++;
            }
            string info = header.ToString();
            if (zh == 0 || !info.Contains("#! entries=" + zh + "\n") ||
                !info.Contains("#! license=https://creativecommons.org/licenses/by-sa/4.0/\n"))
                throw new InvalidDataException("Check CC-CEDICT entry count and licence.");
        }

        keys.Sort((a, b) => {
            int c = a.Name.AsSpan().SequenceCompareTo(b.Name);
            return c == 0 ? a.Offset.CompareTo(b.Offset) : c;
        });

        using var writer = new BinaryWriter(File.Open(output, FileMode.CreateNew, FileAccess.Write));
        writer.Write(Encoding.ASCII.GetBytes("ISPDIC01"));
        writer.Write(keys.Count);
        int bytes = 0;
        foreach (Key key in keys) bytes = checked(bytes + 7 + key.Name.Length);
        writer.Write(bytes);
        writer.Write(checked((int)data.Length));
        foreach (Key key in keys)
        {
            writer.Write((byte)key.Name.Length);
            writer.Write(key.Name);
            writer.Write(key.Offset);
            writer.Write(key.Length);
        }
        data.WriteTo(writer.BaseStream);
        return header.ToString().TrimEnd();
    }

    // Normalize only the index. Keep all original spelling and case in the data.
    private static string Normalize(string word)
    {
        // Equivalent to normalize() in dictionary.rs. NFKC would also merge
        // distinct entries such as the accounting symbol 〸 and character 十.
        var builder = new StringBuilder();
        foreach (char c in word.Trim())
            builder.Append(c >= '！' && c <= '～' ? (char)(c - 0xfee0) : c);
        string result = builder.ToString().ToLowerInvariant().Replace('’', '\'').Replace('‘', '\'');
        if (string.IsNullOrEmpty(result)) throw new InvalidDataException("Empty headword.");
        return result;
    }
}
