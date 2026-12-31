package com.requiem.app.data.lists

import org.junit.Assert.assertEquals
import org.junit.Test

class ListMergeTest {
    private fun merge(base: String, mine: String, now: String) =
        mergeKeys(base.map(Char::toString), mine.map(Char::toString), now.map(Char::toString)).joinToString("")

    @Test fun nobodyElseChangedIt() = assertEquals("cax", merge("abc", "cax", "abc"))
    @Test fun whatOthersDidStays() {
        assertEquals("abcyx", merge("abc", "abcx", "abcy"))
        assertEquals("bcy", merge("abc", "bc", "abcy"))
        assertEquals("ac", merge("abc", "abc", "ac"))
    }
    @Test fun aSongAddedInTheMiddleGoesAfterTheSameSong() = assertEquals("axbcy", merge("abc", "axbc", "abcy"))
    @Test fun aSongAddedAfterOneSomebodyRemovedKeepsItsPlace() = assertEquals("axc", merge("abc", "abxc", "ac"))
    @Test fun aNewFirstSongIsFirst() = assertEquals("xaby", merge("ab", "xab", "aby"))
    @Test fun movedSongsKeepThePersonsOrder() = assertEquals("cbay", merge("abc", "cba", "abcy"))
    @Test fun sendingItTwiceChangesNothing() {
        assertEquals("abx", merge("ab", "abx", "abx"))
        assertEquals("abyx", merge("ab", "abx", "abyx"))
    }
    @Test fun theSameSongTwiceIsTwoPlaces() = assertEquals(listOf("a#1", "b#1", "a#2"), songKeys(listOf("a", "b", "a")))
}
