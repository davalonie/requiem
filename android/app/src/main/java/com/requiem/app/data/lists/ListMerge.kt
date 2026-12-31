package com.requiem.app.data.lists

/**
 * What a playlist becomes when the person changed it on the phone while it could also change on the server.
 * [base] is the order they started from, [mine] how they left it and [now] how the server has it. What they removed
 * goes, what they added comes in where they put it, and what others did meanwhile stays.
 */
fun mergeKeys(base: List<String>, mine: List<String>, now: List<String>): List<String> {
    if (now == base) return mine
    val before = base.toSet()
    val wanted = mine.toSet()
    val removed = before - wanted
    var out = now.filter { it !in removed }
    // Songs moved by hand keep the person's order, in the places those songs have now.
    if (base.filter { it in wanted } != mine.filter { it in before }) {
        val here = out.filter { it in before }.toSet()
        val order = mine.filter { it in here }.iterator()
        out = out.map { if (it in here) order.next() else it }
    }
    val result = out.toMutableList()
    val present = result.toHashSet()
    val lastKept = mine.indexOfLast { it in before }
    mine.forEachIndexed { i, key ->
        if (key in before || !present.add(key)) return@forEachIndexed
        // Added at the end: it goes after whatever others added too.
        if (i > lastKept) { result += key; return@forEachIndexed }
        val previous = (i - 1 downTo 0).firstOrNull { mine[it] in present && mine[it] in result }
        result.add(if (previous == null) 0 else result.indexOf(mine[previous]) + 1, key)
    }
    return result
}

/** One name for each place of a list of songs, where the same song may be twice. */
fun songKeys(ids: List<String>): List<String> {
    val seen = HashMap<String, Int>()
    return ids.map { id -> val n = seen.merge(id, 1, Int::plus)!!; "$id#$n" }
}
