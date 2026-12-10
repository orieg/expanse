using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using Xunit;

namespace Expanse.Tests;

public class ExpanseDnsMapTests
{
    private static byte[] Wire(string dotted)
    {
        using var ms = new MemoryStream();
        foreach (string label in dotted.Split('.'))
        {
            if (label.Length > 0)
            {
                byte[] b = Encoding.ASCII.GetBytes(label);
                ms.WriteByte((byte)b.Length);
                ms.Write(b, 0, b.Length);
            }
        }
        ms.WriteByte(0);
        return ms.ToArray();
    }

    [Fact]
    public void RoundTripAndCaseFolding()
    {
        using var zone = new ExpanseDnsMap();
        Assert.True(zone.IsEmpty);
        Assert.Equal(0, zone.Count);
        Assert.Equal(0UL, zone.LongCount);

        byte[] apex = Wire("example.com");
        byte[] www = Wire("www.example.com");

        Assert.True(zone.Insert(apex, 1UL, out ulong old));
        Assert.Equal(0UL, old);

        zone[www] = 2UL;
        Assert.False(zone.Insert(Wire("WWW.Example.COM"), 3UL, out old));
        Assert.Equal(2UL, old);

        Assert.Equal(2UL, zone.LongCount);
        Assert.False(zone.IsEmpty);
        Assert.Equal(3UL, zone[Wire("Www.Example.Com")]);
        Assert.True(zone.ContainsKey(apex));
        Assert.True(zone.ContainsKey(www));
        Assert.False(zone.TryGet(Wire("mail.example.com"), out _));
        Assert.Throws<KeyNotFoundException>(() => _ = zone[Wire("mail.example.com")]);

        nuint used = zone.MemoryUsed;
        Assert.True(used > 0);
        _ = zone.ShrinkToFit();
        Assert.Equal(used, zone.MemoryUsed);

        Assert.True(zone.Remove(www, out old));
        Assert.Equal(3UL, old);
        Assert.False(zone.Remove(www, out _));
        Assert.True(zone.Remove(apex));
        Assert.False(zone.Remove(apex));
        Assert.Equal(0UL, zone.LongCount);
    }

    [Fact]
    public void RejectsInvalidWireNamesAndTreatsAsAbsentOnReads()
    {
        using var zone = new ExpanseDnsMap();
        byte[] apex = Wire("example.com");
        using var tooLongStream = new MemoryStream();
        byte[] maxLabel = new byte[63];
        Array.Fill(maxLabel, (byte)'a');
        for (int i = 0; i < 5; i++)
        {
            tooLongStream.WriteByte(63);
            tooLongStream.Write(maxLabel, 0, maxLabel.Length);
        }
        tooLongStream.WriteByte(0);

        byte[][] badNames =
        [
            [],
            apex[..^1],
            [0xC0, 0x0C],
            tooLongStream.ToArray(),
        ];

        ExpanseDnsInsertStatus[] expectedStatuses =
        [
            ExpanseDnsInsertStatus.Truncated,
            ExpanseDnsInsertStatus.Truncated,
            ExpanseDnsInsertStatus.BadLabel,
            ExpanseDnsInsertStatus.TooLong,
        ];

        for (int i = 0; i < badNames.Length; i++)
        {
            byte[] bad = badNames[i];
            Assert.Equal(expectedStatuses[i], zone.TryInsert(bad, 1UL, out _));
            Assert.Throws<ArgumentException>(() => zone.Set(bad, 1UL));
            Assert.Throws<ArgumentException>(() => zone[bad] = 1UL);
            Assert.False(zone.TryGet(bad, out _));
            Assert.False(zone.ContainsKey(bad));
            Assert.False(zone.Remove(bad));
            Assert.Null(zone.ClosestEncloser(bad));
            Assert.Null(zone.Predecessor(bad));
            Assert.Null(zone.PredecessorName(bad));
        }

        Assert.Equal(0UL, zone.LongCount);
    }

    [Fact]
    public void ClosestEncloserAndPredecessorQueries()
    {
        using var zone = new ExpanseDnsMap();
        byte[] apex = Wire("example.com");
        byte[] www = Wire("www.example.com");
        zone[apex] = 1UL;
        zone[www] = 2UL;

        byte[] deep = Wire("a.b.example.com");
        ExpanseDnsMap.Encloser? enc = zone.ClosestEncloser(deep);
        Assert.NotNull(enc);
        Assert.Equal(4, enc!.Offset);
        Assert.Equal(1UL, enc.Value);
        Assert.Equal(apex, deep[enc.Offset..]);

        Assert.Equal(new ExpanseDnsMap.Encloser(0, 2UL), zone.ClosestEncloser(www));
        Assert.Null(zone.ClosestEncloser(Wire("example.org")));

        byte[] mail = Wire("mail.example.com");
        Assert.Equal(1UL, zone.Predecessor(mail));
        ExpanseDnsMap.Entry? pred = zone.PredecessorName(mail);
        Assert.NotNull(pred);
        Assert.Equal(apex, pred!.Name);
        Assert.Equal(1UL, pred.Value);

        ExpanseDnsMap.Entry? predWww = zone.PredecessorName(Wire("WWW.EXAMPLE.COM"));
        Assert.NotNull(predWww);
        Assert.Equal(www, predWww!.Name);
        Assert.Equal(2UL, predWww.Value);

        Assert.Null(zone.Predecessor(Wire("com")));
        Assert.Null(zone.PredecessorName(Wire("com")));
    }

    [Fact]
    public void OrderedWalkAndClear()
    {
        using var zone = new ExpanseDnsMap();
        Assert.Null(zone.FirstName());
        string[] names = { "www.example.com", "example.com", "org", "A.example.com", "z.org" };
        for (int i = 0; i < names.Length; i++)
        {
            zone[Wire(names[i])] = (ulong)i;
        }
        string[] wantNames = { "example.com", "a.example.com", "www.example.com", "org", "z.org" };
        ulong[] wantValues = { 1UL, 3UL, 0UL, 2UL, 4UL };

        int n = 0;
        for (ExpanseDnsMap.Entry? cur = zone.FirstName(); cur != null; cur = zone.SuccessorName(cur.Name))
        {
            Assert.True(n < wantNames.Length, "walk visited too many names");
            Assert.Equal(Wire(wantNames[n]), cur.Name);
            Assert.Equal(wantValues[n], cur.Value);
            n++;
        }
        Assert.Equal(wantNames.Length, n);

        ExpanseDnsMap.Entry? next = zone.SuccessorName(Wire("MAIL.example.com"));
        Assert.NotNull(next);
        Assert.Equal(Wire("www.example.com"), next!.Name);
        Assert.Null(zone.SuccessorName(Wire("z.org")));
        foreach (byte[] bad in new[] { Array.Empty<byte>(), new byte[] { 3, (byte)'c', (byte)'o', (byte)'m' }, new byte[] { 0xc0, 0x0c } })
        {
            Assert.Null(zone.SuccessorName(bad));
        }

        // A walk that removes the name it holds still visits every later name.
        int visited = 0;
        for (ExpanseDnsMap.Entry? cur = zone.FirstName(); cur != null; cur = zone.SuccessorName(cur.Name))
        {
            Assert.True(zone.Remove(cur.Name));
            visited++;
        }
        Assert.Equal(wantNames.Length, visited);
        Assert.Equal(0UL, zone.LongCount);

        foreach (string name in names)
        {
            zone[Wire(name)] = 1UL;
        }
        Assert.True(zone.MemoryUsed > 0);
        zone.Clear();
        Assert.Equal(0UL, zone.LongCount);
        Assert.Equal((nuint)0, zone.MemoryUsed);
        Assert.Null(zone.FirstName());
        zone[Wire("example.org")] = 5UL;
        Assert.Equal(1UL, zone.LongCount);
    }
}
